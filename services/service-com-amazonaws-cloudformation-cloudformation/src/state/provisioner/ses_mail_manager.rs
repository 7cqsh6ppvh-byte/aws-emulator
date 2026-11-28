// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of Amazon SES Mail Manager's own control plane: the five
//! `AWS::SES::MailManager*` resources a template declares. One file of [`super`]'s per-type
//! arms and of its catalogue, dispatched to by its `Provisioner::MailManagerResource`
//! variant, which carries which of the five the declaration is ([`Resource`]).
//!
//! Each of them is created by that service's own `Create…` call and removed by its own
//! `Delete…`, over the in-process transport an awsJson service is reached on
//! ([`call_json_rpc`] on [`AWS_JSON_1_0`], the protocol its model declares) — so a resource a
//! stack creates is the same resource a client's own call would have created and that
//! service's own `Get…` reports it. Every property of one of these types IS the member of the
//! same name on its create, so there is no re-casing anywhere in this file; a declared
//! property no arm maps onto the request is REFUSED rather than dropped, so a stack never
//! reports a resource configured with less than its declaration asked for.
//!
//! None of the five identities is a value a naming rule could compute: each create takes no
//! member for the resource's identifier and answers the one Mail Manager minted (an
//! `AddressListId`, an `ArchiveId`, a `RelayId`, a `RuleSetId`, a `TrafficPolicyId`), which is
//! why [`super::super::template::identity_is_service_assigned`] names all five — the values
//! the naming rules computed for one are stand-ins until its create has answered. The name a
//! declaration states is what the resource is CALLED, and it travels on the create as that
//! call's own name member.
//!
//! The ARN each type publishes is READ BACK off the owning service's own report of the
//! resource the create just made ([`reported_resource`]), never composed here: `ArchiveArn`,
//! `AddressListArn`, `RelayArn`, `RuleSetArn` and `TrafficPolicyArn` are that service's to
//! decide, and an ARCHIVE's `ArchiveState` is too. So the stack's outputs and a client's own
//! `Get…` of the resource agree by construction.
//!
//! The tags CloudFormation gives a resource travel beside the declaration's own on the create
//! itself, as the `TagList` of `{Key, Value}` pairs every one of those calls takes — which is
//! what makes a stack's tags visible through that service's `ListTagsForResource`.

use super::*;

/// Which of the five Mail Manager resources a declaration is, carried by the one
/// `Provisioner` variant these arms are reached through so the five share one set of arms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Resource {
    /// `AWS::SES::MailManagerAddressList`.
    AddressList,
    /// `AWS::SES::MailManagerArchive`.
    Archive,
    /// `AWS::SES::MailManagerRelay`.
    Relay,
    /// `AWS::SES::MailManagerRuleSet`.
    RuleSet,
    /// `AWS::SES::MailManagerTrafficPolicy`.
    TrafficPolicy,
}

/// The resource-type names of the five, which the registry of recognised types, the
/// return-value catalogue and the primary-identifier table each key an entry by
/// ([`super::super::template`] re-exports them), re-exported here so an arm names the type it
/// serves by the same const.
pub(in crate::state) use super::super::template::{
    SES_MAILMANAGER_ADDRESS_LIST, SES_MAILMANAGER_ARCHIVE, SES_MAILMANAGER_RELAY,
    SES_MAILMANAGER_RULE_SET, SES_MAILMANAGER_TRAFFIC_POLICY,
};

/// Mail Manager's signing name, from its model (`sigv4Name: ses`) — a name it SHARES with
/// Amazon SES's classic and v2 surfaces, which is why every call here NAMES the operation it
/// makes ([`call_mail_manager`]): the operation is what tells the claimants of that name
/// apart in the diagnostic a refusal is reported with, where that family's rows live
/// ([`super::provisioning::sdk_diagnostics`]). The service shape its awsJson1_0
/// `X-Amz-Target` names an operation under is that model's own local name.
const MAIL_MANAGER_SIGNING_NAME: &str = "ses";
const MAIL_MANAGER_TARGET_PREFIX: &str = "MailManagerSvc";

/// The operations these arms call, as Mail Manager's own model names them. Each of them is a
/// row of that diagnostic table, so a refusal of one is reported the way that service's own
/// SDK raises it.
const CREATE_ADDRESS_LIST: &str = "CreateAddressList";
const GET_ADDRESS_LIST: &str = "GetAddressList";
const DELETE_ADDRESS_LIST: &str = "DeleteAddressList";
const CREATE_ARCHIVE: &str = "CreateArchive";
const GET_ARCHIVE: &str = "GetArchive";
const DELETE_ARCHIVE: &str = "DeleteArchive";
const CREATE_RELAY: &str = "CreateRelay";
const GET_RELAY: &str = "GetRelay";
const DELETE_RELAY: &str = "DeleteRelay";
const CREATE_RULE_SET: &str = "CreateRuleSet";
const GET_RULE_SET: &str = "GetRuleSet";
const DELETE_RULE_SET: &str = "DeleteRuleSet";
const CREATE_TRAFFIC_POLICY: &str = "CreateTrafficPolicy";
const GET_TRAFFIC_POLICY: &str = "GetTrafficPolicy";
const DELETE_TRAFFIC_POLICY: &str = "DeleteTrafficPolicy";

/// The error code Mail Manager answers for a resource it does not hold
/// (`ResourceNotFoundException`, the modelled refusal of its reads and of the deletes that
/// model one).
const MAIL_MANAGER_RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The error code it answers for a request that conflicts with what the account already holds
/// — a resource name another one of these resources is already using, which the provider of
/// each of these types reports under the resource-provider plugin's ALREADY-EXISTS class
/// rather than under the conflict class the code itself reads like
/// ([`Provisioner::handler_error_class`]).
pub(in crate::state) const MAIL_MANAGER_CONFLICT_EXCEPTION: &str = "ConflictException";

/// The `TagList` member every create of that service takes its tags as — the usual
/// `[{Key, Value}]` list ([`UPPER_CASED_TAG`]).
const TAGS_MEMBER: &str = "Tags";

/// The members each create and each read address a resource of one kind by, and the members
/// each read answers its ARN in.
const ADDRESS_LIST_ID_MEMBER: &str = "AddressListId";
const ADDRESS_LIST_ARN_MEMBER: &str = "AddressListArn";
const ARCHIVE_ID_MEMBER: &str = "ArchiveId";
const ARCHIVE_ARN_MEMBER: &str = "ArchiveArn";
const ARCHIVE_STATE_MEMBER: &str = "ArchiveState";
const RELAY_ID_MEMBER: &str = "RelayId";
const RELAY_ARN_MEMBER: &str = "RelayArn";
const RULE_SET_ID_MEMBER: &str = "RuleSetId";
const RULE_SET_ARN_MEMBER: &str = "RuleSetArn";
const TRAFFIC_POLICY_ID_MEMBER: &str = "TrafficPolicyId";
const TRAFFIC_POLICY_ARN_MEMBER: &str = "TrafficPolicyArn";

/// Every property of each type this file carries onto the owning API, so a declaration
/// stating one outside the set is REFUSED rather than reported as created without it
/// ([`refuse_unmapped_properties`]). A property IS the member of the same name on the
/// create, so this is also the mapping.
fn mapped_properties(resource_kind: Resource) -> &'static [&'static str] {
    match resource_kind {
        Resource::AddressList => &["AddressListName", TAGS_MEMBER],
        Resource::Archive => &["ArchiveName", "KmsKeyArn", "Retention", TAGS_MEMBER],
        Resource::Relay => &[
            "RelayName",
            "ServerName",
            "ServerPort",
            "Authentication",
            TAGS_MEMBER,
        ],
        Resource::RuleSet => &["RuleSetName", "Rules", TAGS_MEMBER],
        Resource::TrafficPolicy => &[
            "TrafficPolicyName",
            "PolicyStatements",
            "DefaultAction",
            "MaxMessageSizeBytes",
            TAGS_MEMBER,
        ],
    }
}

/// Create the Mail Manager resource a declaration of one of the five types asks for, so a
/// client that read the stack's outputs finds it in that service's own `Get…` and
/// `ListTagsForResource`.
///
/// Everything the declaration states is resolved by that service exactly as it is for a
/// client's own call: a name already in use, a retention period it does not admit, a server
/// port outside the range it takes — each is that service's refusal, which fails the resource
/// and rolls the stack back rather than publishing an identifier for a resource nothing holds.
///
/// The identity in force is Mail Manager's: the identifier its create minted becomes this
/// resource's physical id — the value the type's `Ref` returns and the handle every later call
/// on the resource takes — and the ARN the type publishes is read off that service's own
/// report of the resource the create just made.
pub(super) async fn create_mail_manager_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, mapped_properties(resource_kind))?;
    let properties = resource
        .properties
        .as_object()
        .cloned()
        .unwrap_or_else(Map::new);
    let mut request = Map::new();
    for property in mapped_properties(resource_kind) {
        if *property == TAGS_MEMBER {
            continue;
        }
        if let Some(value) = properties.get(*property) {
            request.insert((*property).to_string(), value.clone());
        }
    }
    // Every create of that service takes a `TagList` of its own, so a resource a stack
    // creates carries the tags CloudFormation gives it beside the ones its declaration asks
    // for — the set a client then reads back with `ListTagsForResource`.
    let tags = tags_of(&resource.properties, propagated);
    if !tags.is_empty() {
        request.insert(
            TAGS_MEMBER.to_string(),
            tags_as_list(&tags, UPPER_CASED_TAG),
        );
    }

    let answered = call_mail_manager(
        ctx,
        region,
        create_operation(resource_kind),
        &Value::Object(request),
    )
    .await?;
    let id_member = id_member(resource_kind);
    let minted = reported_text(&answered, id_member)
        .filter(|minted| !minted.is_empty())
        .ok_or_else(|| Refusal {
            // There would be no handle a client could call that service with, and nothing
            // for the stack to publish, so this is a failed create rather than a created
            // resource.
            code: "InternalFailure".to_string(),
            message: format!(
                "the Amazon SES Mail Manager control plane answered a created resource \
                 without {id_member}"
            ),
        })?;

    // The ARN the stack publishes is the one that service reports for the resource it just
    // created, and an archive's state is that service's too: reading them back is also what
    // establishes that the identifier the stack is about to publish is one Mail Manager
    // resolves. A resource that service does not report right after it answered the create is
    // a FAILED create rather than a created one — the resource would otherwise keep the ARN
    // the naming rules computed as a stand-in, and the stack would publish an ARN the owning
    // service resolves nothing for.
    let read = read_operation(resource_kind);
    let reported = reported_resource(ctx, region, resource_kind, &minted)
        .await?
        .ok_or_else(|| Refusal {
            code: "InternalFailure".to_string(),
            message: format!(
                "the Amazon SES Mail Manager control plane answered a created resource that \
                 its own {read} does not report"
            ),
        })?;
    let mut attributes = BTreeMap::new();
    attributes.insert(id_member.to_string(), minted.clone());
    // The ARN is the owning service's, never composed here: a report that does not carry it
    // would leave the resource with the stand-in the naming rules computed, which the stack
    // would then publish as if that service had answered it — so it fails the create exactly
    // as a missing id does.
    let arn_member = arn_member(resource_kind);
    let arn = reported_text(&reported, arn_member).ok_or_else(|| Refusal {
        code: "InternalFailure".to_string(),
        message: format!(
            "the Amazon SES Mail Manager control plane reports the created resource without \
             {arn_member}"
        ),
    })?;
    attributes.insert(arn_member.to_string(), arn);
    if resource_kind == Resource::Archive {
        if let Some(state) = reported_text(&reported, ARCHIVE_STATE_MEMBER) {
            attributes.insert(ARCHIVE_STATE_MEMBER.to_string(), state);
        }
    }
    Ok(Created {
        physical_resource_id: Some(minted),
        attributes,
    })
}

/// Delete the Mail Manager resource a stack created, by the identifier it was created under —
/// this resource's physical id.
///
/// One that service no longer holds (`ResourceNotFoundException`, judged on the CODE and never
/// on a message that carries the request's own values) is already in the state the delete asks
/// for. A deleted ARCHIVE is not gone but `PENDING_DELETION`, which is that service's own
/// documented teardown ("permanently deleted 30 days after entering the pending deletion
/// state") and nothing this delete waits on.
pub(super) async fn delete_mail_manager_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    let mut request = Map::new();
    request.insert(
        id_member(resource_kind).to_string(),
        Value::String(physical_resource_id.to_string()),
    );
    match call_mail_manager(
        ctx,
        region,
        delete_operation(resource_kind),
        &Value::Object(request),
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == MAIL_MANAGER_RESOURCE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The resource's configuration as Mail Manager reports it, for drift detection: its own read
/// of the resource this physical id names, under the properties the type declares those
/// members as. One that service no longer holds was deleted, which is what `None` reports.
///
/// A property the read does not report is not evidence of anything ([`super::drift`]), which
/// is why only the members each read really answers are mapped.
pub(super) async fn describe_mail_manager_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    Ok(
        reported_resource(ctx, region, resource_kind, physical_resource_id)
            .await?
            .map(|reported| {
                reported_as_properties(&reported, reported_members(resource_kind))
            }),
    )
}

/// Which of the five a resource type is, or `None` for a type that is none of them — which is
/// what leaves every other type to the answer [`super::provisioner_for`] already gave it.
pub(super) fn mail_manager_provisioner_for(resource_type: &str) -> Option<Resource> {
    match resource_type {
        SES_MAILMANAGER_ADDRESS_LIST => Some(Resource::AddressList),
        SES_MAILMANAGER_ARCHIVE => Some(Resource::Archive),
        SES_MAILMANAGER_RELAY => Some(Resource::Relay),
        SES_MAILMANAGER_RULE_SET => Some(Resource::RuleSet),
        SES_MAILMANAGER_TRAFFIC_POLICY => Some(Resource::TrafficPolicy),
        _ => None,
    }
}

/// Mail Manager's own report of ONE resource, by the identifier it minted for it, or `None`
/// where it no longer holds one under that identifier — judged on that service's own
/// not-found CODE.
async fn reported_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let mut request = Map::new();
    request.insert(
        id_member(resource_kind).to_string(),
        Value::String(physical_resource_id.to_string()),
    );
    match call_mail_manager(
        ctx,
        region,
        read_operation(resource_kind),
        &Value::Object(request),
    )
    .await
    {
        Ok(answered) => Ok(Some(answered)),
        Err(refusal) if refusal.code == MAIL_MANAGER_RESOURCE_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// Call one operation of that service on the awsJson1_0 wire its model declares, naming the
/// operation so a refusal is reported the way that service's own SDK raises it — which is
/// also what identifies Mail Manager among the services sharing the `ses` signing name.
async fn call_mail_manager(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    operation: &str,
    request: &Value,
) -> Result<Value, Refusal> {
    crate::state::provisioning::call_json_rpc_named(
        ctx,
        MAIL_MANAGER_SIGNING_NAME,
        region,
        AWS_JSON_1_0,
        &format!("{MAIL_MANAGER_TARGET_PREFIX}.{operation}"),
        operation,
        request,
    )
    .await
}

/// The call that creates a resource of one kind.
fn create_operation(resource_kind: Resource) -> &'static str {
    match resource_kind {
        Resource::AddressList => CREATE_ADDRESS_LIST,
        Resource::Archive => CREATE_ARCHIVE,
        Resource::Relay => CREATE_RELAY,
        Resource::RuleSet => CREATE_RULE_SET,
        Resource::TrafficPolicy => CREATE_TRAFFIC_POLICY,
    }
}

/// The call that reads ONE resource of one kind, which is where its ARN and an archive's state
/// are read from.
fn read_operation(resource_kind: Resource) -> &'static str {
    match resource_kind {
        Resource::AddressList => GET_ADDRESS_LIST,
        Resource::Archive => GET_ARCHIVE,
        Resource::Relay => GET_RELAY,
        Resource::RuleSet => GET_RULE_SET,
        Resource::TrafficPolicy => GET_TRAFFIC_POLICY,
    }
}

/// The call that removes a resource of one kind.
fn delete_operation(resource_kind: Resource) -> &'static str {
    match resource_kind {
        Resource::AddressList => DELETE_ADDRESS_LIST,
        Resource::Archive => DELETE_ARCHIVE,
        Resource::Relay => DELETE_RELAY,
        Resource::RuleSet => DELETE_RULE_SET,
        Resource::TrafficPolicy => DELETE_TRAFFIC_POLICY,
    }
}

/// The member a create answers the minted identifier in, which is also the member every later
/// call on the resource addresses it by and the attribute the type publishes it as.
fn id_member(resource_kind: Resource) -> &'static str {
    match resource_kind {
        Resource::AddressList => ADDRESS_LIST_ID_MEMBER,
        Resource::Archive => ARCHIVE_ID_MEMBER,
        Resource::Relay => RELAY_ID_MEMBER,
        Resource::RuleSet => RULE_SET_ID_MEMBER,
        Resource::TrafficPolicy => TRAFFIC_POLICY_ID_MEMBER,
    }
}

/// The member a read answers the resource's ARN in, which is also the attribute the type
/// publishes it as.
fn arn_member(resource_kind: Resource) -> &'static str {
    match resource_kind {
        Resource::AddressList => ADDRESS_LIST_ARN_MEMBER,
        Resource::Archive => ARCHIVE_ARN_MEMBER,
        Resource::Relay => RELAY_ARN_MEMBER,
        Resource::RuleSet => RULE_SET_ARN_MEMBER,
        Resource::TrafficPolicy => TRAFFIC_POLICY_ARN_MEMBER,
    }
}

/// The members one read reports under the names the type declares them as, which is what a
/// drift read compares the declaration against. Every one of them is the member of the SAME
/// name, exactly as the create's are.
fn reported_members(resource_kind: Resource) -> &'static [(&'static str, &'static str)] {
    match resource_kind {
        Resource::AddressList => &[("AddressListName", "AddressListName")],
        Resource::Archive => &[
            ("ArchiveName", "ArchiveName"),
            ("KmsKeyArn", "KmsKeyArn"),
            ("Retention", "Retention"),
        ],
        Resource::Relay => &[
            ("RelayName", "RelayName"),
            ("ServerName", "ServerName"),
            ("ServerPort", "ServerPort"),
            ("Authentication", "Authentication"),
        ],
        Resource::RuleSet => &[("RuleSetName", "RuleSetName"), ("Rules", "Rules")],
        Resource::TrafficPolicy => &[
            ("TrafficPolicyName", "TrafficPolicyName"),
            ("PolicyStatements", "PolicyStatements"),
            ("DefaultAction", "DefaultAction"),
            ("MaxMessageSizeBytes", "MaxMessageSizeBytes"),
        ],
    }
}
