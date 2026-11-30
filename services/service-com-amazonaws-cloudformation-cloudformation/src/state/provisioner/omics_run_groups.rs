// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of AWS HealthOmics' own control plane: the run group an
//! `AWS::Omics::RunGroup` declares. One file of [`super`]'s per-type arms, dispatched to by its
//! `Provisioner`.
//!
//! A run group is the quota a set of workflow runs shares: `CreateRunGroup` takes the group's
//! name and the four caps it enforces, takes NO identifier at all, and answers the `id` AWS
//! HealthOmics minted (`^[0-9]+$`) with the ARN it built around it. That id is the type's
//! primary identifier — what its `Ref` returns — so it becomes the resource's physical id, and
//! it is the `id` label `GetRunGroup`, `UpdateRunGroup` and `DeleteRunGroup` each address one
//! by.
//!
//! The type's properties ARE `CreateRunGroup`'s own members ([`OMICS_RUN_GROUP_MEMBERS`]) once
//! their initials are lower-cased: `restJson1` carries a member under its own name unless the
//! model renames it, and that operation renames none. The one property that is not a member of
//! the create as the template spells it is the tag set: the type publishes `Tags` as a MAP,
//! which is the `TagMap` that operation's own `tags` member takes.
//!
//! What a group REPORTS is that service's — the id it minted, the ARN it built around it and
//! the instant it recorded the group at — so each published value is read off its own report of
//! the group rather than computed here.

use super::*;

/// AWS HealthOmics' signing name, from its model (`sigv4Name: omics`), which speaks
/// `restJson1` — so its calls ride on [`call_rest_json_named`], each on the URI its own
/// operation's `@http` binding declares, naming the operation so a refusal is reported the way
/// that service's own SDK raises it.
pub(super) const OMICS_SIGNING_NAME: &str = "omics";

/// The collection `CreateRunGroup` is bound to (`POST /runGroup`), and the collection one group
/// is addressed under by the id that service minted (`GET`/`POST`/`DELETE /runGroup/{id}`).
const RUN_GROUP_URI: &str = "/runGroup";

/// The collection a group's TAGS are addressed under, by the group's own ARN
/// (`/tags/{resourceArn}`): `ListTagsForResource` reads them, `TagResource` writes them and
/// `UntagResource` drops them.
const TAGS_URI: &str = "/tags";

/// The operations this module calls, as AWS HealthOmics' own model names them.
const CREATE_RUN_GROUP: &str = "CreateRunGroup";
const GET_RUN_GROUP: &str = "GetRunGroup";
const UPDATE_RUN_GROUP: &str = "UpdateRunGroup";
const DELETE_RUN_GROUP: &str = "DeleteRunGroup";
const LIST_TAGS_FOR_RESOURCE: &str = "ListTagsForResource";
const TAG_RESOURCE: &str = "TagResource";
const UNTAG_RESOURCE: &str = "UntagResource";

/// The error code that service answers for a run group it does not hold
/// (`ResourceNotFoundException`, the modelled 404 of its read, update and delete).
const OMICS_RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The member the tag set travels as on the create and on `TagResource` alike: the `TagMap` of
/// tag key to value, which is also the member a tag read answers it under.
const TAGS_MEMBER: &str = "tags";

/// The `@idempotencyToken` `CreateRunGroup` requires, and how many characters the token this
/// provisioner sends carries.
///
/// It is derived from the resource's own computed physical id, so a create retried for the same
/// declaration of the same stack asks for the same run group rather than a second one. DERIVED
/// rather than sent as that id: the member's own `@pattern` admits these characters and its
/// `@length` is 1..128, which the derivation is inside.
const REQUEST_ID_MEMBER: &str = "requestId";
const REQUEST_ID_CHARS: usize = 32;

/// The members AWS HealthOmics reports a group's identity and its clock in: the id it minted,
/// the ARN it built around that id and the instant it recorded the group at.
const ID_MEMBER: &str = "id";
const ARN_MEMBER: &str = "arn";
const CREATION_TIME_MEMBER: &str = "creationTime";

/// The properties of the type that are members of `CreateRunGroup`'s request body, each under
/// the member of the same name with its initial lower-cased.
///
/// The tag set is not among them: it is merged with the tags CloudFormation propagates and
/// carried as the `TagMap` that operation takes before it is written ([`tags_of`]).
const OMICS_RUN_GROUP_MEMBERS: &[(&str, &str)] = &[
    ("MaxCpus", "maxCpus"),
    ("MaxDuration", "maxDuration"),
    ("MaxGpus", "maxGpus"),
    ("MaxRuns", "maxRuns"),
    ("Name", "name"),
];

/// The members `UpdateRunGroup` takes of those: every one of them. That call takes the group's
/// `id` together with a new name and each of the four caps, so a changed declaration of any of
/// them is applied to the group that exists rather than replacing it.
const OMICS_RUN_GROUP_UPDATABLE_MEMBERS: &[(&str, &str)] = OMICS_RUN_GROUP_MEMBERS;

/// Every property of the type this arm carries onto the owning API, so a declaration stating
/// one outside the set is REFUSED rather than reported as created without it
/// ([`refuse_unmapped_properties`]): the create's own members above, and the tag set.
const OMICS_RUN_GROUP_MAPPED_PROPERTIES: &[&str] = &[
    "MaxCpus",
    "MaxDuration",
    "MaxGpus",
    "MaxRuns",
    "Name",
    "Tags",
];

/// The members of the request that are NUMBERS on the wire: the four caps a group enforces,
/// each an `Integer` with `@range(min: 1, max: 100000)` in that service's own model.
///
/// A template states a value either in JSON's own spelling or as the TEXT a parameter reference
/// resolves to — `Ref` on a parameter answers that parameter's value, which a stack operation
/// carries as a string whatever the parameter's declared type — so each is read in the one
/// spelling the member takes ([`declared_number`]) before the request is sent. A value already
/// in that spelling is left exactly as it came, and so is one that is neither spelling of a
/// number: the owning operation's own validation is what refuses a value that is no number at
/// all, rather than this dropping it.
const OMICS_CAP_MEMBERS: &[&str] = &["maxCpus", "maxDuration", "maxGpus", "maxRuns"];

/// The attributes the type publishes, each read off that service's own report of the group: the
/// ARN it built, the instant it recorded and the id it minted.
const OMICS_RUN_GROUP_ATTRIBUTE_MEMBERS: &[(&str, &str)] = &[
    ("Arn", ARN_MEMBER),
    ("CreationTime", CREATION_TIME_MEMBER),
    ("Id", ID_MEMBER),
];

/// The scalar properties `GetRunGroup` reports back under the names the type declares, for
/// drift detection: the group's name and the four caps it enforces, every property of the type
/// but its tag set.
const OMICS_RUN_GROUP_REPORTED_PROPERTIES: &[(&str, &str)] = OMICS_RUN_GROUP_MEMBERS;

/// Create the run group an `AWS::Omics::RunGroup` declares, in AWS HealthOmics — so a client
/// that deployed the stack reads the group back through that service's own `GetRunGroup` and
/// `ListRunGroups` for the identity the stack published, and a run really can be placed in it.
///
/// The declaration IS the request ([`OMICS_RUN_GROUP_MEMBERS`]), with the declared tags beside
/// the ones CloudFormation gives the resource ([`tags_of`]) as the `TagMap` that call's own
/// `tags` member takes.
///
/// The identity is that service's: the `id` it answered becomes this resource's physical id —
/// the type's primary identifier, which its `Ref` returns — and the ARN it built around that id
/// and the instant it recorded the group at are the attributes the type publishes beside it,
/// read off its own report of the created group rather than computed here.
pub(super) async fn create_omics_run_group(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, OMICS_RUN_GROUP_MAPPED_PROPERTIES)?;
    let properties = resource
        .properties
        .as_object()
        .cloned()
        .unwrap_or_else(Map::new);
    let mut request = Map::new();
    copy_members(&properties, OMICS_RUN_GROUP_MEMBERS, &mut request);
    carried_as(&mut request);
    request.insert(
        REQUEST_ID_MEMBER.to_string(),
        Value::String(crate::state::stable_identifier_digits(
            &resource.physical_resource_id,
            REQUEST_ID_CHARS,
        )),
    );
    let tags = tags_of(&resource.properties, propagated);
    if !tags.is_empty() {
        request.insert(TAGS_MEMBER.to_string(), Value::Object(tags_as_map(&tags)));
    }
    let answered = call_rest_json_named(
        ctx,
        OMICS_SIGNING_NAME,
        region,
        CREATE_RUN_GROUP,
        "POST",
        RUN_GROUP_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    let id = reported_text(&answered, ID_MEMBER).unwrap_or_default();
    if id.is_empty() {
        // There would be no handle a client could call AWS HealthOmics with, and nothing for
        // the stack to publish, so this is a failed create rather than a created resource.
        return Err(Refusal {
            code: "InternalFailure".to_string(),
            message: "the AWS HealthOmics control plane answered a created run group without \
                      an id"
                .to_string(),
        });
    }
    // The instant the group carries is that service's clock, and the create answers none of it,
    // so every attribute the type publishes is read off that service's own report of the group
    // it just made.
    let reported = read_omics_run_group(ctx, region, &id).await?;
    let attributes = reported
        .as_ref()
        .map(|group| reported_attributes(group, OMICS_RUN_GROUP_ATTRIBUTE_MEMBERS))
        .unwrap_or_default();
    if !attributes.contains_key("Arn") {
        return Err(Refusal {
            code: "InternalFailure".to_string(),
            message: format!(
                "the AWS HealthOmics control plane reports no {ARN_MEMBER} for the run group \
                 {id} it created"
            ),
        });
    }
    Ok(Created {
        physical_resource_id: Some(id),
        attributes,
    })
}

/// Apply a changed declaration to the group the stack created, through `UpdateRunGroup` — the
/// one call that reconfigures a group that exists.
///
/// That call takes the group's name and each of the four caps
/// ([`OMICS_RUN_GROUP_UPDATABLE_MEMBERS`]), addressed by the id that service minted, so every
/// property of the type but its tag set is applied in place. The tags travel separately
/// ([`retag_omics_run_group`]).
pub(super) async fn update_omics_run_group(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Created, Refusal> {
    let properties = declared.as_object().cloned().unwrap_or_else(Map::new);
    let mut request = Map::new();
    copy_members(&properties, OMICS_RUN_GROUP_UPDATABLE_MEMBERS, &mut request);
    carried_as(&mut request);
    call_rest_json_named(
        ctx,
        OMICS_SIGNING_NAME,
        region,
        UPDATE_RUN_GROUP,
        "POST",
        &run_group_uri(&resource.physical_resource_id),
        Some(&Value::Object(request)),
    )
    .await?;
    // The group keeps the identity that service minted, so the attributes the type publishes
    // are re-read from that service rather than assumed unchanged.
    let reported = read_omics_run_group(ctx, region, &resource.physical_resource_id).await?;
    Ok(Created::attributes(
        reported
            .as_ref()
            .map(|group| reported_attributes(group, OMICS_RUN_GROUP_ATTRIBUTE_MEMBERS))
            .unwrap_or_default(),
    ))
}

/// Bring the tags of the group a resource record names to the ones this deployment gives it,
/// through that service's own `TagResource` and `UntagResource`.
///
/// The set is the declaration's own `Tags` beside the ones CloudFormation propagates
/// ([`tags_of`]) — the same set the CREATE applied — so a key outside it is one this deployment
/// no longer gives the resource and is removed, and one in it with another value is re-valued.
/// Where the two already agree nothing is called at all, which is what makes this safe to ask
/// on every deployment; a group that service no longer holds has no tags to reconcile.
///
/// Those calls address a resource by its ARN rather than by the id this resource's physical id
/// is, so the ARN is read off that service's own report of the group.
pub(super) async fn retag_omics_run_group(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
    propagated: &[(String, String)],
) -> Result<(), Refusal> {
    let Some(group) = read_omics_run_group(ctx, region, &resource.physical_resource_id).await?
    else {
        return Ok(());
    };
    let Some(arn) = reported_text(&group, ARN_MEMBER) else {
        return Ok(());
    };
    let uri = format!("{TAGS_URI}/{}", percent_encoded(&arn));
    let answered = match call_rest_json_named(
        ctx,
        OMICS_SIGNING_NAME,
        region,
        LIST_TAGS_FOR_RESOURCE,
        "GET",
        &uri,
        None,
    )
    .await
    {
        Ok(answered) => answered,
        Err(refusal) if refusal.code == OMICS_RESOURCE_NOT_FOUND => return Ok(()),
        Err(refusal) => return Err(refusal),
    };
    // That service answers a resource's tags as the `TagMap` of key to value its own create
    // takes them as, under the same member name.
    let held = reported_tag_map(&answered, TAGS_MEMBER);
    let desired = tags_of(declared, propagated);
    let (added, removed) = tag_delta(&held, &desired);
    if !added.is_empty() {
        call_rest_json_named(
            ctx,
            OMICS_SIGNING_NAME,
            region,
            TAG_RESOURCE,
            "POST",
            &uri,
            Some(&Value::Object(
                [(
                    TAGS_MEMBER.to_string(),
                    Value::Object(tags_as_map(&added)),
                )]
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
            OMICS_SIGNING_NAME,
            region,
            UNTAG_RESOURCE,
            "DELETE",
            &format!("{uri}?{keys}"),
            None,
        )
        .await?;
    }
    Ok(())
}

/// Delete the run group a stack created, addressed by the id AWS HealthOmics minted for it —
/// this resource's physical id. A group it no longer holds (`ResourceNotFoundException`, judged
/// on the CODE and never on a message, which carries the request's own id) is already in the
/// state the delete asks for.
pub(super) async fn delete_omics_run_group(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    match call_rest_json_named(
        ctx,
        OMICS_SIGNING_NAME,
        region,
        DELETE_RUN_GROUP,
        "DELETE",
        &run_group_uri(physical_resource_id),
        None,
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == OMICS_RESOURCE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The group's configuration as AWS HealthOmics reports it, for drift detection:
/// `GetRunGroup`'s own record, read by the id the stack published. One that service no longer
/// holds was deleted.
pub(super) async fn describe_omics_run_group(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    Ok(read_omics_run_group(ctx, region, physical_resource_id)
        .await?
        .map(|group| reported_as_properties(&group, OMICS_RUN_GROUP_REPORTED_PROPERTIES)))
}

/// The group record that service holds under `id`, or `None` when it holds none
/// (`ResourceNotFoundException`, judged on the CODE and never on a message).
async fn read_omics_run_group(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    id: &str,
) -> Result<Option<Value>, Refusal> {
    match call_rest_json_named(
        ctx,
        OMICS_SIGNING_NAME,
        region,
        GET_RUN_GROUP,
        "GET",
        &run_group_uri(id),
        None,
    )
    .await
    {
        Ok(answered) => Ok(Some(answered)),
        Err(refusal) if refusal.code == OMICS_RESOURCE_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// The URI one group is addressed at: the collection and the `id` `@httpLabel` escaped as a
/// single path segment ([`percent_encoded`]), so a value outside that member's own pattern is
/// refused by that service's own validation rather than addressing another path.
fn run_group_uri(id: &str) -> String {
    format!("{RUN_GROUP_URI}/{}", percent_encoded(id))
}

/// Put the numeric members of the request into the spelling they are carried in
/// ([`OMICS_CAP_MEMBERS`]).
fn carried_as(request: &mut Map<String, Value>) {
    for member in OMICS_CAP_MEMBERS {
        let Some(converted) = request.get(*member).and_then(declared_number) else {
            continue;
        };
        request.insert((*member).to_string(), converted);
    }
}
