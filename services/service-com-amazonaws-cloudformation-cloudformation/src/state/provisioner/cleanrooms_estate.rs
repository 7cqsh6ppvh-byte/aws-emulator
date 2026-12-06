// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of the Clean Rooms and Clean Rooms ML control planes: the
//! collaboration and the membership an `AWS::CleanRooms::Collaboration` and an
//! `AWS::CleanRooms::Membership` declare, and the configured model algorithm and its
//! association an `AWS::CleanRoomsML::ConfiguredModelAlgorithm` and an
//! `AWS::CleanRoomsML::ConfiguredModelAlgorithmAssociation` declare. One file of [`super`]'s
//! per-type arms, dispatched to by its `Provisioner`.
//!
//! The four types are one ESTATE: a membership is created inside the collaboration its
//! declaration names, and an association is created under that membership and points at an
//! algorithm — which is why they share a file, as the Amazon GameLift Servers estate's types
//! do ([`super::gamelift_estate`]).
//!
//! Every type's properties ARE its create's own members once each initial is lower-cased
//! ([`camel_cased`], which walks the nested property types the same way: a member
//! specification's `AccountId` is that member's `accountId`, a payment configuration's
//! `QueryCompute.IsResponsible` is `queryCompute.isResponsible`, a container
//! configuration's `Entrypoint` is `entrypoint`, and so on). Two things do not travel that
//! way:
//!
//! * `Tags`, which every one of the four types publishes as the usual `[{Key, Value}]` list
//!   while each create takes a tag MAP ([`tags_as_map`]);
//! * a member specification's `MLMemberAbilities`, whose API member is `mlMemberAbilities`
//!   rather than the `mLMemberAbilities` a lower-cased initial alone gives
//!   ([`MEMBER_RENAMED_MEMBERS`]). The collaboration's own `CreatorMLMemberAbilities` and
//!   that structure's `CustomMLMemberAbilities` are NOT renamed: a lower-cased initial
//!   already spells each of those members.
//!
//! The identity of each of the four is its OWNING service's:
//!
//! * Clean Rooms mints the collaboration's and the membership's `id` — neither create takes
//!   one — and that uuid is what either type's `Ref` returns and what every call on the
//!   resource is addressed by, so it is this resource's physical id;
//! * Clean Rooms ML mints the `configuredModelAlgorithmArn` and the
//!   `configuredModelAlgorithmAssociationArn`, which is what either of those types' `Ref`
//!   returns and the handle every call on one takes, exactly as a training dataset's ARN is
//!   ([`super::cleanrooms_ml_training_datasets`]).
//!
//! The values beside each identity are those services' too, and no create reports them all,
//! so they are read off the owning service's own report of the resource the create just made:
//! a collaboration's and a membership's off the record its create answered, an association's
//! collaboration and membership off `GetConfiguredModelAlgorithmAssociation` — the
//! collaboration an association belongs to being the one Clean Rooms ML resolved from the
//! membership, never a value computed here.
//!
//! There is no UPDATE arm for any of the four: a changed declaration replaces the resource
//! ([`super::template::replacement_properties`]) rather than being reported as applied by
//! nothing, which is the position an `AWS::CleanRoomsML::TrainingDataset` is in.

use super::*;

/// Clean Rooms' signing name, from its model (`sigv4Name: cleanrooms`), which speaks
/// `restJson1` — so its calls ride on [`call_rest_json_named`], each on the URI its own
/// operation's `@http` binding declares, naming the operation so a refusal is reported the way
/// that service's own SDK raises it.
pub(super) const CLEANROOMS_SIGNING_NAME: &str = "cleanrooms";

/// The `AWS::<Namespace>::<Resource>` type of a CLEAN ROOMS COLLABORATION: "the multi-party
/// data share environment", which that service's own `CreateCollaboration` makes and
/// `DeleteCollaboration` removes. The middle segment is that model's own `awsService.sdkId`
/// (`CleanRooms`).
///
/// "Ref returns the collaboration identifier" — the uuid Clean Rooms minted, which is the
/// `collaborationIdentifier` every call on a collaboration takes — and `Fn::GetAtt` reads
/// [`COLLABORATION_ATTRIBUTES`].
pub const CLEANROOMS_COLLABORATION: &str = "AWS::CleanRooms::Collaboration";

/// The `AWS::<Namespace>::<Resource>` type of a CLEAN ROOMS MEMBERSHIP: one account's
/// participation in such a collaboration, which `CreateMembership` makes and
/// `DeleteMembership` removes.
///
/// "Ref returns the membership identifier" — the uuid Clean Rooms minted, which is the
/// `membershipIdentifier` every call on a membership takes — and `Fn::GetAtt` reads
/// [`MEMBERSHIP_ATTRIBUTES`].
pub const CLEANROOMS_MEMBERSHIP: &str = "AWS::CleanRooms::Membership";

/// The `AWS::<Namespace>::<Resource>` type of a CLEAN ROOMS ML CONFIGURED MODEL ALGORITHM:
/// the container configuration a custom model is trained with, which that service's own
/// `CreateConfiguredModelAlgorithm` makes and `DeleteConfiguredModelAlgorithm` removes. The
/// middle segment is that model's own `awsService.sdkId` (`CleanRoomsML`), the same segment
/// an `AWS::CleanRoomsML::TrainingDataset` carries.
///
/// `Ref` returns the ARN that service minted — the type's primary identifier — and
/// `Fn::GetAtt` reads [`CONFIGURED_MODEL_ALGORITHM_ARN_ATTRIBUTE`].
pub const CLEANROOMSML_CONFIGURED_MODEL_ALGORITHM: &str =
    "AWS::CleanRoomsML::ConfiguredModelAlgorithm";

/// The `AWS::<Namespace>::<Resource>` type of a CLEAN ROOMS ML CONFIGURED MODEL ALGORITHM
/// ASSOCIATION: one such algorithm made available inside a collaboration through a
/// membership, which `CreateConfiguredModelAlgorithmAssociation` makes and
/// `DeleteConfiguredModelAlgorithmAssociation` removes.
///
/// `Ref` returns the ARN that service minted — the type's primary identifier — and
/// `Fn::GetAtt` reads [`CONFIGURED_MODEL_ALGORITHM_ASSOCIATION_ATTRIBUTES`].
pub const CLEANROOMSML_CONFIGURED_MODEL_ALGORITHM_ASSOCIATION: &str =
    "AWS::CleanRoomsML::ConfiguredModelAlgorithmAssociation";

/// Clean Rooms' ARN namespace (`arnNamespace: cleanrooms`), and the resource paths a
/// collaboration's and a membership's ARN carry before the uuid that service minted
/// (`CollaborationArn`:
/// `^arn:aws:[\w]+:[\w]{2}-[\w]{4,9}-[\d]:[\d]{12}:collaboration/[\d\w-]+$`, and the same
/// shape under `membership` for a `MembershipArn`).
pub const CLEANROOMS_ARN_NAMESPACE: &str = "cleanrooms";
/// See [`CLEANROOMS_ARN_NAMESPACE`].
pub const CLEANROOMS_COLLABORATION_PATH: &str = "collaboration";
/// See [`CLEANROOMS_ARN_NAMESPACE`].
pub const CLEANROOMS_MEMBERSHIP_PATH: &str = "membership";
/// The resource paths a configured model algorithm's and an association's ARN carry
/// (`ConfiguredModelAlgorithmArn`:
/// `^arn:aws[-a-z]*:cleanrooms-ml:[-a-z0-9]+:[0-9]{12}:configured-model-algorithm/[-a-zA-Z0-9_/.]+$`,
/// and `ConfiguredModelAlgorithmAssociationArn`, whose path is
/// `membership/<uuid>/configured-model-algorithm-association/<id>`).
pub const CLEANROOMSML_CONFIGURED_MODEL_ALGORITHM_PATH: &str = "configured-model-algorithm";
/// See [`CLEANROOMSML_CONFIGURED_MODEL_ALGORITHM_PATH`].
pub const CLEANROOMSML_ASSOCIATION_PATH: &str = "configured-model-algorithm-association";

/// The `Fn::GetAtt` values an [`CLEANROOMS_COLLABORATION`] publishes: the ARN Clean Rooms
/// built around the uuid it minted, and that uuid itself — which is also what the type's
/// `Ref` returns.
pub const COLLABORATION_ATTRIBUTES: &[&str] = &[ARN_ATTRIBUTE, COLLABORATION_IDENTIFIER_ATTRIBUTE];

/// The `Fn::GetAtt` values a [`CLEANROOMS_MEMBERSHIP`] publishes: the ARN Clean Rooms built
/// around the uuid it minted, that uuid itself — what the type's `Ref` returns — and the
/// collaboration the membership is in, as its ARN and as the account that created it.
pub const MEMBERSHIP_ATTRIBUTES: &[&str] = &[
    ARN_ATTRIBUTE,
    COLLABORATION_ARN_ATTRIBUTE,
    COLLABORATION_CREATOR_ACCOUNT_ID_ATTRIBUTE,
    MEMBERSHIP_IDENTIFIER_ATTRIBUTE,
];

/// The one `Fn::GetAtt` value a [`CLEANROOMSML_CONFIGURED_MODEL_ALGORITHM`] publishes, which
/// is also what its `Ref` returns.
pub const CONFIGURED_MODEL_ALGORITHM_ARN_ATTRIBUTE: &str = "ConfiguredModelAlgorithmArn";

/// The `Fn::GetAtt` values a [`CLEANROOMSML_CONFIGURED_MODEL_ALGORITHM_ASSOCIATION`]
/// publishes: the ARN Clean Rooms ML minted — what its `Ref` returns — and the membership it
/// was made under beside the collaboration that service resolved from that membership.
pub const CONFIGURED_MODEL_ALGORITHM_ASSOCIATION_ATTRIBUTES: &[&str] = &[
    COLLABORATION_IDENTIFIER_ATTRIBUTE,
    CONFIGURED_MODEL_ALGORITHM_ASSOCIATION_ARN_ATTRIBUTE,
    MEMBERSHIP_IDENTIFIER_ATTRIBUTE,
];

/// See [`CONFIGURED_MODEL_ALGORITHM_ASSOCIATION_ATTRIBUTES`].
pub const CONFIGURED_MODEL_ALGORITHM_ASSOCIATION_ARN_ATTRIBUTE: &str =
    "ConfiguredModelAlgorithmAssociationArn";
/// The attribute each of these types publishes the resource's own ARN as.
pub const ARN_ATTRIBUTE: &str = "Arn";
/// The attribute a collaboration publishes its uuid as, and an association the collaboration
/// it belongs to.
pub const COLLABORATION_IDENTIFIER_ATTRIBUTE: &str = "CollaborationIdentifier";
/// The attribute a membership publishes its uuid as, and an association the membership it was
/// made under.
pub const MEMBERSHIP_IDENTIFIER_ATTRIBUTE: &str = "MembershipIdentifier";
/// The attributes a membership publishes its collaboration's ARN and creator account under.
pub const COLLABORATION_ARN_ATTRIBUTE: &str = "CollaborationArn";
/// See [`COLLABORATION_ARN_ATTRIBUTE`].
pub const COLLABORATION_CREATOR_ACCOUNT_ID_ATTRIBUTE: &str = "CollaborationCreatorAccountId";

/// The collections the two Clean Rooms creates are bound to (`POST /collaborations`,
/// `POST /memberships`). ONE resource is addressed under each by the uuid that service minted
/// (`GET`/`DELETE /collaborations/{collaborationIdentifier}`, and the same under
/// `/memberships`).
const COLLABORATIONS_URI: &str = "/collaborations";
const MEMBERSHIPS_URI: &str = "/memberships";

/// The collection `CreateConfiguredModelAlgorithm` is bound to
/// (`POST /configured-model-algorithms`); one algorithm is addressed under it by the ARN Clean
/// Rooms ML minted. An ASSOCIATION's collection hangs off ONE membership
/// (`POST /memberships/{membershipIdentifier}/configured-model-algorithm-associations`).
const CONFIGURED_MODEL_ALGORITHMS_URI: &str = "/configured-model-algorithms";
const ASSOCIATIONS_PATH_SEGMENT: &str = "configured-model-algorithm-associations";

/// The operations this module calls, as the two owning services' own models name them.
const CREATE_COLLABORATION: &str = "CreateCollaboration";
const GET_COLLABORATION: &str = "GetCollaboration";
const DELETE_COLLABORATION: &str = "DeleteCollaboration";
const CREATE_MEMBERSHIP: &str = "CreateMembership";
const GET_MEMBERSHIP: &str = "GetMembership";
const DELETE_MEMBERSHIP: &str = "DeleteMembership";
const CREATE_CONFIGURED_MODEL_ALGORITHM: &str = "CreateConfiguredModelAlgorithm";
const GET_CONFIGURED_MODEL_ALGORITHM: &str = "GetConfiguredModelAlgorithm";
const DELETE_CONFIGURED_MODEL_ALGORITHM: &str = "DeleteConfiguredModelAlgorithm";
const CREATE_ASSOCIATION: &str = "CreateConfiguredModelAlgorithmAssociation";
const GET_ASSOCIATION: &str = "GetConfiguredModelAlgorithmAssociation";
const DELETE_ASSOCIATION: &str = "DeleteConfiguredModelAlgorithmAssociation";

/// The error code both services answer for a resource they do not hold
/// (`ResourceNotFoundException`, the modelled 404 of every read and delete that declares one,
/// and of the create that resolves the algorithm an association is asked to point at).
///
/// A refusal carrying it keeps the class that code falls in
/// ([`super::provisioning::handler_error_code`] answers `NotFound`), which is the class the
/// recorded reason of an association declaring an algorithm Clean Rooms ML does not hold
/// carries (in the behavioral corpus `simparity-behavioral-aws-v1`, check
/// `cleanrooms__cleanroomsml__cloudformation.deploy-cfn-cleanroomsml-association-nonexistent-algorithm-rejected`),
/// so no arm of [`super::Provisioner::handler_error_class`] names these types.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The member each create takes the tag MAP as.
const TAGS_MEMBER: &str = "tags";

/// The properties `CreateCollaboration` takes as the member of the same name with a
/// lower-cased initial, which is every property of the type but its `Tags` ([`tags_of`] reads
/// those). Read off that operation's own input shape
/// (`smithy_query(query="operation",operation="CreateCollaboration")`).
const COLLABORATION_PROPERTIES: &[&str] = &[
    "AllowedResultRegions",
    "AnalyticsEngine",
    "AutoApprovedChangeRequestTypes",
    "CreatorDisplayName",
    "CreatorMLMemberAbilities",
    "CreatorMemberAbilities",
    "CreatorPaymentConfiguration",
    "DataEncryptionMetadata",
    "Description",
    "IsMetricsEnabled",
    "JobLogStatus",
    "Members",
    "Name",
    "QueryLogStatus",
];

/// The properties `CreateMembership` takes the same way, read off its own input shape.
const MEMBERSHIP_PROPERTIES: &[&str] = &[
    "CollaborationIdentifier",
    "DefaultJobResultConfiguration",
    "DefaultResultConfiguration",
    "IsMetricsEnabled",
    "JobLogStatus",
    "PaymentConfiguration",
    "QueryLogStatus",
];

/// The properties `CreateConfiguredModelAlgorithm` takes the same way, read off its own input
/// shape.
const CONFIGURED_MODEL_ALGORITHM_PROPERTIES: &[&str] = &[
    "Description",
    "InferenceContainerConfig",
    "KmsKeyArn",
    "Name",
    "RoleArn",
    "TrainingContainerConfig",
];

/// The properties `CreateConfiguredModelAlgorithmAssociation` takes in its BODY, read off its
/// own input shape. Its `MembershipIdentifier` is not among them: that member is an
/// `@httpLabel`, so it addresses the collection the association is created in
/// ([`associations_uri`]) rather than travelling in the body.
const ASSOCIATION_PROPERTIES: &[&str] = &[
    "ConfiguredModelAlgorithmArn",
    "Description",
    "Name",
    "PrivacyConfiguration",
];

/// The members a re-cased initial alone does not spell, because the owning model writes the
/// member in a case the property's own spelling does not reduce to: a collaboration member's
/// `MLMemberAbilities` is `MemberSpecification$mlMemberAbilities`, where lower-casing the
/// initial alone would give `mLMemberAbilities`.
const MEMBER_RENAMED_MEMBERS: &[(&str, &str)] = &[("mLMemberAbilities", "mlMemberAbilities")];

/// The property a collaboration declares its other members under, whose entries carry the one
/// renamed member above.
const MEMBERS_PROPERTY: &str = "Members";

/// The member each Clean Rooms create and read answers the whole record in, and the members of
/// that record this module reads.
const COLLABORATION_MEMBER: &str = "collaboration";
const MEMBERSHIP_MEMBER: &str = "membership";
const ID_MEMBER: &str = "id";
const ARN_MEMBER: &str = "arn";
const COLLABORATION_ARN_MEMBER: &str = "collaborationArn";
const COLLABORATION_CREATOR_ACCOUNT_ID_MEMBER: &str = "collaborationCreatorAccountId";

/// The members Clean Rooms ML answers the two minted ARNs in, and the two identifiers its read
/// of an association reports beside them.
const CONFIGURED_MODEL_ALGORITHM_ARN_MEMBER: &str = "configuredModelAlgorithmArn";
const ASSOCIATION_ARN_MEMBER: &str = "configuredModelAlgorithmAssociationArn";
const COLLABORATION_IDENTIFIER_MEMBER: &str = "collaborationIdentifier";
const MEMBERSHIP_IDENTIFIER_MEMBER: &str = "membershipIdentifier";

/// The members `GetCollaboration` reports under the properties the type declares them as.
///
/// The composite properties are NOT among them: Clean Rooms reports a collaboration's members
/// as the account's OWN membership summary rather than as the `Members` the creator declared,
/// and a property the actual document does not carry is not evidence of anything
/// ([`super::drift`]).
const REPORTED_COLLABORATION: &[(&str, &str)] = &[
    ("AnalyticsEngine", "analyticsEngine"),
    ("CreatorDisplayName", "creatorDisplayName"),
    ("Description", "description"),
    ("JobLogStatus", "jobLogStatus"),
    ("Name", "name"),
    ("QueryLogStatus", "queryLogStatus"),
];

/// The members `GetMembership` reports under the properties the type declares them as.
const REPORTED_MEMBERSHIP: &[(&str, &str)] = &[
    ("CollaborationIdentifier", "collaborationId"),
    ("JobLogStatus", "jobLogStatus"),
    ("QueryLogStatus", "queryLogStatus"),
];

/// The members `GetConfiguredModelAlgorithm` reports under the properties the type declares
/// them as.
const REPORTED_CONFIGURED_MODEL_ALGORITHM: &[(&str, &str)] = &[
    ("Description", "description"),
    ("KmsKeyArn", "kmsKeyArn"),
    ("Name", "name"),
    ("RoleArn", "roleArn"),
];

/// The members `GetConfiguredModelAlgorithmAssociation` reports under the properties the type
/// declares them as.
const REPORTED_ASSOCIATION: &[(&str, &str)] = &[
    (
        "ConfiguredModelAlgorithmArn",
        CONFIGURED_MODEL_ALGORITHM_ARN_MEMBER,
    ),
    ("Description", "description"),
    ("MembershipIdentifier", MEMBERSHIP_IDENTIFIER_MEMBER),
    ("Name", "name"),
];

// ---------------------------------------------------------------------------
// AWS::CleanRooms::Collaboration
// ---------------------------------------------------------------------------

/// Create the collaboration an `AWS::CleanRooms::Collaboration` declares, so a client that
/// deployed the stack reads it back through Clean Rooms' own `GetCollaboration` and finds it in
/// `ListCollaborations` rather than nothing at all.
///
/// Everything the declaration states is resolved by Clean Rooms exactly as it is for a
/// client's own call: a member ability outside that service's enum, or a payment configuration
/// it does not accept, is its refusal, which fails the resource and rolls the stack back rather
/// than publishing an identifier for a collaboration nothing holds.
pub(super) async fn create_collaboration(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let mut request = declared_members(resource, COLLABORATION_PROPERTIES)?;
    rename_member_abilities(&mut request);
    insert_tags(&mut request, resource, propagated);
    let answered = call_rest_json_named(
        ctx,
        CLEANROOMS_SIGNING_NAME,
        region,
        CREATE_COLLABORATION,
        "POST",
        COLLABORATIONS_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    let Some(record) = answered.get(COLLABORATION_MEMBER) else {
        return Err(answered_without(COLLABORATION_MEMBER));
    };
    let id = reported_text(record, ID_MEMBER).unwrap_or_default();
    if id.is_empty() {
        // There would be no handle a client could call Clean Rooms with, and nothing for the
        // stack to publish, so this is a failed create rather than a created resource.
        return Err(answered_without(ID_MEMBER));
    }
    let mut attributes = BTreeMap::new();
    attributes.insert(COLLABORATION_IDENTIFIER_ATTRIBUTE.to_string(), id.clone());
    if let Some(arn) = reported_text(record, ARN_MEMBER) {
        attributes.insert(ARN_ATTRIBUTE.to_string(), arn);
    }
    Ok(Created {
        physical_resource_id: Some(id),
        attributes,
    })
}

/// Delete the collaboration a stack created, by the uuid it was created under — this
/// resource's physical id.
///
/// `DeleteCollaboration` declares no 404 at all, so a collaboration that service no longer
/// holds is already in the state the delete asks for and its answer says so; the
/// not-found guard is kept for the code its sibling deletes do answer, judged on the CODE and
/// never on a message that carries the request's own values.
pub(super) async fn delete_collaboration(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    delete_at(
        ctx,
        CLEANROOMS_SIGNING_NAME,
        region,
        DELETE_COLLABORATION,
        &format!("{COLLABORATIONS_URI}/{}", percent_encoded(physical_resource_id)),
    )
    .await
}

/// The collaboration's configuration as Clean Rooms reports it, for drift detection: its own
/// read's answer, under the properties the type declares those members as
/// ([`REPORTED_COLLABORATION`]). A collaboration that service no longer holds was deleted,
/// which is what `None` reports.
pub(super) async fn describe_collaboration(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let Some(answered) = read_at(
        ctx,
        CLEANROOMS_SIGNING_NAME,
        region,
        GET_COLLABORATION,
        &format!("{COLLABORATIONS_URI}/{}", percent_encoded(physical_resource_id)),
    )
    .await?
    else {
        return Ok(None);
    };
    let Some(record) = answered.get(COLLABORATION_MEMBER) else {
        return Ok(None);
    };
    Ok(Some(reported_as_properties(record, REPORTED_COLLABORATION)))
}

// ---------------------------------------------------------------------------
// AWS::CleanRooms::Membership
// ---------------------------------------------------------------------------

/// Create the membership an `AWS::CleanRooms::Membership` declares, so a client that deployed
/// the stack reads it back through Clean Rooms' own `GetMembership`.
///
/// The collaboration the declaration names is resolved by that service: a
/// `CollaborationIdentifier` naming none is its own `ResourceNotFoundException`, which fails
/// the resource and rolls the stack back.
pub(super) async fn create_membership(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let mut request = declared_members(resource, MEMBERSHIP_PROPERTIES)?;
    insert_tags(&mut request, resource, propagated);
    let answered = call_rest_json_named(
        ctx,
        CLEANROOMS_SIGNING_NAME,
        region,
        CREATE_MEMBERSHIP,
        "POST",
        MEMBERSHIPS_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    let Some(record) = answered.get(MEMBERSHIP_MEMBER) else {
        return Err(answered_without(MEMBERSHIP_MEMBER));
    };
    let id = reported_text(record, ID_MEMBER).unwrap_or_default();
    if id.is_empty() {
        return Err(answered_without(ID_MEMBER));
    }
    let mut attributes = BTreeMap::new();
    attributes.insert(MEMBERSHIP_IDENTIFIER_ATTRIBUTE.to_string(), id.clone());
    for (attribute, member) in [
        (ARN_ATTRIBUTE, ARN_MEMBER),
        (COLLABORATION_ARN_ATTRIBUTE, COLLABORATION_ARN_MEMBER),
        (
            COLLABORATION_CREATOR_ACCOUNT_ID_ATTRIBUTE,
            COLLABORATION_CREATOR_ACCOUNT_ID_MEMBER,
        ),
    ] {
        if let Some(value) = reported_text(record, member) {
            attributes.insert(attribute.to_string(), value);
        }
    }
    Ok(Created {
        physical_resource_id: Some(id),
        attributes,
    })
}

/// Delete the membership a stack created, by the uuid it was created under — this resource's
/// physical id. One that service no longer holds (`ResourceNotFoundException`, judged on the
/// CODE) is already in the state the delete asks for.
pub(super) async fn delete_membership(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    delete_at(
        ctx,
        CLEANROOMS_SIGNING_NAME,
        region,
        DELETE_MEMBERSHIP,
        &format!("{MEMBERSHIPS_URI}/{}", percent_encoded(physical_resource_id)),
    )
    .await
}

/// The membership's configuration as Clean Rooms reports it, for drift detection
/// ([`REPORTED_MEMBERSHIP`]). One that service no longer holds was deleted, which is what
/// `None` reports.
pub(super) async fn describe_membership(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let Some(answered) = read_at(
        ctx,
        CLEANROOMS_SIGNING_NAME,
        region,
        GET_MEMBERSHIP,
        &format!("{MEMBERSHIPS_URI}/{}", percent_encoded(physical_resource_id)),
    )
    .await?
    else {
        return Ok(None);
    };
    let Some(record) = answered.get(MEMBERSHIP_MEMBER) else {
        return Ok(None);
    };
    Ok(Some(reported_as_properties(record, REPORTED_MEMBERSHIP)))
}

// ---------------------------------------------------------------------------
// AWS::CleanRoomsML::ConfiguredModelAlgorithm
// ---------------------------------------------------------------------------

/// Create the configured model algorithm an `AWS::CleanRoomsML::ConfiguredModelAlgorithm`
/// declares, so a client that deployed the stack reads it back through Clean Rooms ML's own
/// `GetConfiguredModelAlgorithm`.
///
/// The ARN that service minted becomes this resource's physical id — the primary identifier of
/// the type, and the handle every call on an algorithm takes.
pub(super) async fn create_configured_model_algorithm(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let mut request = declared_members(resource, CONFIGURED_MODEL_ALGORITHM_PROPERTIES)?;
    insert_tags(&mut request, resource, propagated);
    let answered = call_rest_json_named(
        ctx,
        cleanrooms_ml_training_datasets::CLEANROOMSML_SIGNING_NAME,
        region,
        CREATE_CONFIGURED_MODEL_ALGORITHM,
        "POST",
        CONFIGURED_MODEL_ALGORITHMS_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    let arn = reported_text(&answered, CONFIGURED_MODEL_ALGORITHM_ARN_MEMBER).unwrap_or_default();
    if arn.is_empty() {
        return Err(answered_without(CONFIGURED_MODEL_ALGORITHM_ARN_MEMBER));
    }
    let mut attributes = BTreeMap::new();
    attributes.insert(
        CONFIGURED_MODEL_ALGORITHM_ARN_ATTRIBUTE.to_string(),
        arn.clone(),
    );
    Ok(Created {
        physical_resource_id: Some(arn),
        attributes,
    })
}

/// Delete the configured model algorithm a stack created, by the ARN it was created under.
pub(super) async fn delete_configured_model_algorithm(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    delete_at(
        ctx,
        cleanrooms_ml_training_datasets::CLEANROOMSML_SIGNING_NAME,
        region,
        DELETE_CONFIGURED_MODEL_ALGORITHM,
        &configured_model_algorithm_uri(physical_resource_id),
    )
    .await
}

/// The algorithm's configuration as Clean Rooms ML reports it, for drift detection
/// ([`REPORTED_CONFIGURED_MODEL_ALGORITHM`]). The container configurations are not among the
/// members compared: that service reports them as the shape its own model spells in lower camel
/// case, and a mapping this module would have to invent is worse than no evidence — the
/// position a training dataset's `TrainingData` is in.
pub(super) async fn describe_configured_model_algorithm(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let Some(answered) = read_at(
        ctx,
        cleanrooms_ml_training_datasets::CLEANROOMSML_SIGNING_NAME,
        region,
        GET_CONFIGURED_MODEL_ALGORITHM,
        &configured_model_algorithm_uri(physical_resource_id),
    )
    .await?
    else {
        return Ok(None);
    };
    Ok(Some(reported_as_properties(
        &answered,
        REPORTED_CONFIGURED_MODEL_ALGORITHM,
    )))
}

// ---------------------------------------------------------------------------
// AWS::CleanRoomsML::ConfiguredModelAlgorithmAssociation
// ---------------------------------------------------------------------------

/// Create the association an `AWS::CleanRoomsML::ConfiguredModelAlgorithmAssociation`
/// declares, so a client that deployed the stack finds it in Clean Rooms ML's own
/// `ListConfiguredModelAlgorithmAssociations` for the membership it was made under.
///
/// The membership the declaration names addresses the collection the association is created in,
/// and the algorithm it points at is resolved by that service: either one it does not hold is
/// its own `ResourceNotFoundException`, which fails the resource and rolls the stack back with
/// that service's own sentence as the reason.
///
/// The collaboration the association belongs to is that service's to resolve — it reads it off
/// the membership — so it is read off its own report of the association the create just made,
/// never computed here.
pub(super) async fn create_association(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let membership = declared_membership(resource)?;
    let mut request = declared_members(resource, ASSOCIATION_PROPERTIES)?;
    insert_tags(&mut request, resource, propagated);
    let answered = call_rest_json_named(
        ctx,
        cleanrooms_ml_training_datasets::CLEANROOMSML_SIGNING_NAME,
        region,
        CREATE_ASSOCIATION,
        "POST",
        &associations_uri(&membership),
        Some(&Value::Object(request)),
    )
    .await?;
    let arn = reported_text(&answered, ASSOCIATION_ARN_MEMBER).unwrap_or_default();
    if arn.is_empty() {
        return Err(answered_without(ASSOCIATION_ARN_MEMBER));
    }
    let mut attributes = BTreeMap::new();
    attributes.insert(
        CONFIGURED_MODEL_ALGORITHM_ASSOCIATION_ARN_ATTRIBUTE.to_string(),
        arn.clone(),
    );
    attributes.insert(MEMBERSHIP_IDENTIFIER_ATTRIBUTE.to_string(), membership);
    // The collaboration is read off that service's own report of the association the create
    // just made; a report carrying none contributes no attribute rather than an invented one.
    if let Some(reported) = reported_association(ctx, region, &arn).await? {
        for (attribute, member) in [
            (
                COLLABORATION_IDENTIFIER_ATTRIBUTE,
                COLLABORATION_IDENTIFIER_MEMBER,
            ),
            (MEMBERSHIP_IDENTIFIER_ATTRIBUTE, MEMBERSHIP_IDENTIFIER_MEMBER),
        ] {
            if let Some(value) = reported_text(&reported, member) {
                attributes.insert(attribute.to_string(), value);
            }
        }
    }
    Ok(Created {
        physical_resource_id: Some(arn),
        attributes,
    })
}

/// Delete the association a stack created, by the ARN it was created under — this resource's
/// physical id, whose own path carries the membership that delete is addressed under
/// ([`membership_of`]).
pub(super) async fn delete_association(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    let Some(uri) = association_uri(physical_resource_id) else {
        // The id names no membership, so no call could address one association; there is
        // nothing of this resource left in that service to remove.
        return Ok(());
    };
    delete_at(
        ctx,
        cleanrooms_ml_training_datasets::CLEANROOMSML_SIGNING_NAME,
        region,
        DELETE_ASSOCIATION,
        &uri,
    )
    .await
}

/// The association's configuration as Clean Rooms ML reports it, for drift detection
/// ([`REPORTED_ASSOCIATION`]). One that service no longer holds was deleted, which is what
/// `None` reports.
pub(super) async fn describe_association(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    Ok(reported_association(ctx, region, physical_resource_id)
        .await?
        .map(|reported| reported_as_properties(&reported, REPORTED_ASSOCIATION)))
}

/// Clean Rooms ML's own report of ONE association, by the ARN it minted, or `None` where that
/// service no longer holds it.
async fn reported_association(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    association_arn: &str,
) -> Result<Option<Value>, Refusal> {
    let Some(uri) = association_uri(association_arn) else {
        return Ok(None);
    };
    read_at(
        ctx,
        cleanrooms_ml_training_datasets::CLEANROOMSML_SIGNING_NAME,
        region,
        GET_ASSOCIATION,
        &uri,
    )
    .await
}

// ---------------------------------------------------------------------------
// Shared reading and addressing
// ---------------------------------------------------------------------------

/// The declared properties this type's create takes, as that call's own members: the catalogued
/// properties the declaration states, with every object key's initial lower-cased
/// ([`camel_cased`]).
fn declared_members(
    resource: &StoredResource,
    catalogue: &[&str],
) -> Result<Map<String, Value>, Refusal> {
    let properties = resource
        .properties
        .as_object()
        .cloned()
        .unwrap_or_else(Map::new);
    let mut declared = Map::new();
    for property in catalogue {
        if let Some(value) = properties.get(*property) {
            declared.insert((*property).to_string(), value.clone());
        }
    }
    match camel_cased(&Value::Object(declared), 0)? {
        Value::Object(members) => Ok(members),
        // `camel_cased` answers an object for an object, so nothing reaches this; a request
        // stating no member is refused by that operation's own validation rather than by a
        // panic here.
        _ => Ok(Map::new()),
    }
}

/// The tags this resource carries, as the tag MAP each of these creates takes, added to
/// `request` where there are any.
fn insert_tags(
    request: &mut Map<String, Value>,
    resource: &StoredResource,
    propagated: &[(String, String)],
) {
    let tags = tags_as_map(&tags_of(&resource.properties, propagated));
    if !tags.is_empty() {
        request.insert(TAGS_MEMBER.to_string(), Value::Object(tags));
    }
}

/// Rename the one member a lower-cased initial does not spell, inside every entry of a
/// collaboration's `Members` list ([`MEMBER_RENAMED_MEMBERS`]).
fn rename_member_abilities(request: &mut Map<String, Value>) {
    let member = lower_initial(MEMBERS_PROPERTY);
    let Some(Value::Array(entries)) = request.get_mut(&member) else {
        return;
    };
    for entry in entries {
        let Some(members) = entry.as_object_mut() else {
            continue;
        };
        for (written, modelled) in MEMBER_RENAMED_MEMBERS {
            if let Some(value) = members.remove(*written) {
                members.insert((*modelled).to_string(), value);
            }
        }
    }
}

/// The membership an association's declaration names, which addresses the collection it is
/// created in. A declaration stating none names no collection, so there is no call to make:
/// that is a failed resource rather than an association created under another membership.
///
/// The property is REQUIRED by the type, so a declaration reaching here without it was
/// already refused by CloudFormation's own property validation; this is the arm that keeps a
/// request from being sent to a collection the declaration never named.
fn declared_membership(resource: &StoredResource) -> Result<String, Refusal> {
    declared_text(&resource.properties, MEMBERSHIP_IDENTIFIER_ATTRIBUTE).ok_or_else(|| Refusal {
        code: "InternalFailure".to_string(),
        message: format!(
            "the declaration states no {MEMBERSHIP_IDENTIFIER_ATTRIBUTE}, so no membership \
             holds the association it asks for"
        ),
    })
}

/// The collection one membership's associations live under
/// (`/memberships/{membershipIdentifier}/configured-model-algorithm-associations`).
fn associations_uri(membership_identifier: &str) -> String {
    format!(
        "{MEMBERSHIPS_URI}/{}/{ASSOCIATIONS_PATH_SEGMENT}",
        percent_encoded(membership_identifier)
    )
}

/// The URI ONE association is addressed at: its collection, then the
/// `configuredModelAlgorithmAssociationArn` `@httpLabel` escaped as a single path segment
/// ([`percent_encoded`]) so an ARN's own `:` and `/` address one association rather than
/// another path. `None` for an ARN whose path names no membership.
fn association_uri(association_arn: &str) -> Option<String> {
    let membership = membership_of(association_arn)?;
    Some(format!(
        "{}/{}",
        associations_uri(&membership),
        percent_encoded(association_arn)
    ))
}

/// The membership an association ARN's own path names: that ARN's resource part is
/// `membership/<uuid>/configured-model-algorithm-association/<id>`
/// (`ConfiguredModelAlgorithmAssociationArn`'s declared pattern), so the uuid after the
/// `membership` segment is the membership every call on the association is addressed under.
fn membership_of(association_arn: &str) -> Option<String> {
    let mut segments = association_arn.split('/');
    let leading = segments.next()?;
    if !leading.ends_with(&format!(":{CLEANROOMS_MEMBERSHIP_PATH}")) {
        return None;
    }
    let membership = segments.next()?;
    (!membership.is_empty()).then(|| membership.to_string())
}

/// The URI ONE configured model algorithm is addressed at: the collection, then its ARN
/// escaped as a single path segment.
fn configured_model_algorithm_uri(configured_model_algorithm_arn: &str) -> String {
    format!(
        "{CONFIGURED_MODEL_ALGORITHMS_URI}/{}",
        percent_encoded(configured_model_algorithm_arn)
    )
}

/// One of these services' own read, or `None` where it no longer holds the resource
/// (`ResourceNotFoundException`, judged on the CODE and never on a message that carries the
/// request's own values).
async fn read_at(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    signing_name: &str,
    region: &str,
    operation: &str,
    uri: &str,
) -> Result<Option<Value>, Refusal> {
    match call_rest_json_named(ctx, signing_name, region, operation, "GET", uri, None).await {
        Ok(answered) => Ok(Some(answered)),
        Err(refusal) if refusal.code == RESOURCE_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// One of these services' own delete; a resource it no longer holds is already in the state the
/// delete asks for.
async fn delete_at(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    signing_name: &str,
    region: &str,
    operation: &str,
    uri: &str,
) -> Result<(), Refusal> {
    match call_rest_json_named(ctx, signing_name, region, operation, "DELETE", uri, None).await {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == RESOURCE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// A created resource whose owning service answered without the member that IS its identity:
/// there would be no handle a client could call that service with, and nothing for the stack to
/// publish, so this is a failed create rather than a created resource.
fn answered_without(member: &str) -> Refusal {
    Refusal {
        code: "InternalFailure".to_string(),
        message: format!(
            "the owning control plane answered a created resource without {member}"
        ),
    }
}
