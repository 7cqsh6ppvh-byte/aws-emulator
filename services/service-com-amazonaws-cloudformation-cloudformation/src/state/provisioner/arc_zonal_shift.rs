// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of Amazon Application Recovery Controller's ZONAL SHIFT
//! plane: the zonal autoshift configuration of one managed resource, and the account's own
//! autoshift observer notification status. One file of [`super`]'s per-type arms, dispatched
//! to by its `Provisioner`, with both types' own names beside them so the registry of
//! recognised types, the return-value catalogue and the naming rules cannot spell them
//! differently.
//!
//! ## What the two types are
//!
//! Neither is a resource a create MINTS. ARC "models no operation that creates a managed
//! resource" — the service that owns a load balancer or an Auto Scaling group is what
//! registers it — so what a template declares here is a CONFIGURATION ARC holds ABOUT
//! something that already exists:
//!
//! * `AWS::ARCZonalShift::ZonalAutoshiftConfiguration` is the pair of records ARC keeps for
//!   ONE managed resource: the practice run configuration
//!   (`CreatePracticeRunConfiguration` puts one in place, `UpdatePracticeRunConfiguration`
//!   changes it, `DeletePracticeRunConfiguration` takes it away) and the zonal autoshift
//!   status (`UpdateZonalAutoshiftConfiguration` writes it, and that call is documented
//!   idempotent). The resource is identified by the `ResourceIdentifier` the declaration
//!   states — "the identifier is the Amazon Resource Name (ARN) for the resource" — which is
//!   therefore this resource's physical id and what its `Ref` returns
//!   ([`super::super::template::declared_name_property`] names the property), and nothing of
//!   that identifier is ARC's to mint.
//! * `AWS::ARCZonalShift::AutoshiftObserverNotificationStatus` is the ONE setting an account
//!   and Region hold: `UpdateAutoshiftObserverNotificationStatus` takes the status and no
//!   identifier at all, and `GetAutoshiftObserverNotificationStatus` answers it the same way
//!   — so the resource's identity is the ACCOUNT and the REGION whose setting it is, and a
//!   second declaration of the type in the same account names the same resource. Deleting it
//!   puts the setting back where it was before any stack declared it, which is the narrower
//!   `DISABLED` the service documents as the un-opted-in value — the position
//!   `AWS::SSM::ServiceSetting`'s delete is in ([`super::ssm_service_settings`]).
//!
//! ## The ORDER the configuration's calls are made in
//!
//! Zonal autoshift rests on the practice run configuration: "practice runs must be
//! configured for zonal autoshift to be enabled" (the `DeletePracticeRunConfiguration`
//! documentation), so ARC refuses `ENABLED` for a resource holding no configuration and
//! refuses to delete the configuration of a resource whose autoshift is enabled. A
//! deployment of this type therefore puts the configuration in place BEFORE it enables
//! autoshift, and withdraws the authorization BEFORE it takes the configuration away —
//! which is the order a client making the same calls has to take.
//!
//! Every property mapping here is the one difference between a CloudFormation property name
//! and the API member it is: the initial letter's case ([`camel_cased`] forward,
//! [`upper_initialled`] back), which holds for the practice run configuration's own members
//! and for the control conditions inside it (`smithy_query(query="shape",
//! shape="PracticeRunConfiguration,ControlCondition",
//! model_path="services/service-com-amazonaws-arczonalshift-percdataplane/smithy-model/\
//! com-amazonaws-arczonalshift-percdataplane.json")`).

use super::*;

/// ARC Zonal Shift's signing name, from its model (`sigv4Name: arc-zonal-shift`), which
/// speaks `restJson1` — so its calls ride on [`call_rest_json_named`], each on the URI its
/// own operation's `@http` binding declares, naming the operation so a refusal is reported
/// the way that service's own SDK raises it.
const ARC_ZONAL_SHIFT_SIGNING_NAME: &str = "arc-zonal-shift";

/// The two resource types this module provisions. The middle segment is that model's own
/// `awsService.cloudFormationName` (`ARCZonalShift`).
pub(in crate::state) const ARC_ZONAL_SHIFT_ZONAL_AUTOSHIFT_CONFIGURATION: &str =
    "AWS::ARCZonalShift::ZonalAutoshiftConfiguration";
/// See [`ARC_ZONAL_SHIFT_ZONAL_AUTOSHIFT_CONFIGURATION`].
pub(in crate::state) const ARC_ZONAL_SHIFT_AUTOSHIFT_OBSERVER_NOTIFICATION_STATUS: &str =
    "AWS::ARCZonalShift::AutoshiftObserverNotificationStatus";

/// The property a zonal autoshift configuration names the managed resource it is FOR by,
/// which is this resource's identity: every call of that service on one takes it as its
/// `resourceIdentifier`, and no part of it is ARC's to mint.
pub(in crate::state) const RESOURCE_IDENTIFIER_PROPERTY: &str = "ResourceIdentifier";

/// The two configuration properties of that type: the status authorising ARC to shift
/// traffic away for the resource, and the practice run configuration the weekly runs are
/// made from.
const ZONAL_AUTOSHIFT_STATUS_PROPERTY: &str = "ZonalAutoshiftStatus";
const PRACTICE_RUN_CONFIGURATION_PROPERTY: &str = "PracticeRunConfiguration";

/// The one property of the notification-status type: the setting to put in force.
const STATUS_PROPERTY: &str = "Status";

/// The two `Fn::GetAtt` attributes an
/// [`ARC_ZONAL_SHIFT_AUTOSHIFT_OBSERVER_NOTIFICATION_STATUS`] publishes, in the sorted order
/// a resource's own attribute map holds them in: the ACCOUNT and the REGION whose setting the
/// resource is, which are also the two parts of the type's primary identifier
/// ([`super::super::template::composite_identity_properties`]).
///
/// Neither is a member of the wire at all — the update takes the status alone — so the
/// setting is the singleton of the account and Region the call was signed for, and both
/// values are ones these naming rules compute rather than ones ARC assigns.
pub(in crate::state) const AUTOSHIFT_OBSERVER_NOTIFICATION_STATUS_ATTRIBUTES: &[&str] =
    &[ACCOUNT_ID_ATTRIBUTE, REGION_ATTRIBUTE];
/// See [`AUTOSHIFT_OBSERVER_NOTIFICATION_STATUS_ATTRIBUTES`].
pub(in crate::state) const ACCOUNT_ID_ATTRIBUTE: &str = "AccountId";
/// See [`AUTOSHIFT_OBSERVER_NOTIFICATION_STATUS_ATTRIBUTES`].
pub(in crate::state) const REGION_ATTRIBUTE: &str = "Region";

/// The members those calls take the values above as: each is the property with its initial
/// letter lower-cased.
const RESOURCE_IDENTIFIER_MEMBER: &str = "resourceIdentifier";
const ZONAL_AUTOSHIFT_STATUS_MEMBER: &str = "zonalAutoshiftStatus";
const PRACTICE_RUN_CONFIGURATION_MEMBER: &str = "practiceRunConfiguration";
const STATUS_MEMBER: &str = "status";

/// The URIs those operations are bound to: the practice run configuration collection
/// (`POST /configuration`) and one resource's configuration inside it
/// (`PATCH`/`DELETE /configuration/{resourceIdentifier}`), one managed resource
/// (`PUT`/`GET /managedresources/{resourceIdentifier}`) and the account's own setting
/// (`PUT`/`GET /autoshift-observer-notification`).
const CONFIGURATION_URI: &str = "/configuration";
const MANAGED_RESOURCES_URI: &str = "/managedresources";
const AUTOSHIFT_OBSERVER_NOTIFICATION_URI: &str = "/autoshift-observer-notification";

/// The operations this module asks for, by name: named rather than spelled at each call
/// because a refusal is reported as the refusal of the operation the provider named, so the
/// name in the report and the name on the wire cannot drift apart.
const CREATE_PRACTICE_RUN_CONFIGURATION: &str = "CreatePracticeRunConfiguration";
const UPDATE_PRACTICE_RUN_CONFIGURATION: &str = "UpdatePracticeRunConfiguration";
const DELETE_PRACTICE_RUN_CONFIGURATION: &str = "DeletePracticeRunConfiguration";
const UPDATE_ZONAL_AUTOSHIFT_CONFIGURATION: &str = "UpdateZonalAutoshiftConfiguration";
const GET_MANAGED_RESOURCE: &str = "GetManagedResource";
const UPDATE_OBSERVER_NOTIFICATION_STATUS: &str = "UpdateAutoshiftObserverNotificationStatus";
const GET_OBSERVER_NOTIFICATION_STATUS: &str = "GetAutoshiftObserverNotificationStatus";

/// The two values both of this service's status enums admit (`ZonalAutoshiftStatus` and
/// `AutoshiftObserverNotificationStatus` are each `ENABLED | DISABLED`).
///
/// `DISABLED` is the one this module ever states of its own accord: it is the value that
/// WITHDRAWS an authorization — the setting an account that never set one reports, and the
/// status a resource no caller has enabled autoshift for carries — so putting it back is
/// what taking either resource away means. `ENABLED` is never invented here; a declaration
/// asking for it states it.
const DISABLED: &str = "DISABLED";
const ENABLED: &str = "ENABLED";

/// The error codes ARC answers for a target it holds no managed resource of this account
/// for: the read's own 404, and the 403 every call whose authorization is decided before the
/// target is resolved answers. A configuration of a resource ARC no longer manages is one
/// nothing could be read back for or taken away, which is what each arm below reads them as
/// — judged on the CODE and never on a message, which carries the request's own values.
const ARC_RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";
const ARC_ACCESS_DENIED: &str = "AccessDeniedException";

// ---------------------------------------------------------------------------
// AWS::ARCZonalShift::ZonalAutoshiftConfiguration
// ---------------------------------------------------------------------------

/// Put the zonal autoshift configuration an `AWS::ARCZonalShift::ZonalAutoshiftConfiguration`
/// declares in force for the managed resource its `ResourceIdentifier` names, so a client
/// that deployed the stack and then calls `arc-zonal-shift get-managed-resource` for that
/// resource reads the practice run configuration and the autoshift status the template asked
/// for.
///
/// The practice run configuration goes in FIRST, because zonal autoshift can only be
/// `ENABLED` where ARC holds one; a declaration naming a resource ARC does not manage is that
/// service's own refusal, reported as the failure of this resource rather than as a resource
/// the stack created.
///
/// A declaration that states NEITHER record still names a managed resource, so the resource
/// ARC holds is read back: a stack that reported this resource created while ARC manages
/// nothing under that identifier would be publishing a configuration of nothing.
pub(super) async fn create_zonal_autoshift_configuration(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    let identifier = declared_resource_identifier(resource, &resource.properties)?;
    let practice_run = declared_practice_run_configuration(&resource.properties)?;
    let status = declared_status(&resource.properties, ZONAL_AUTOSHIFT_STATUS_PROPERTY);
    if let Some(configuration) = &practice_run {
        create_practice_run_configuration(ctx, region, &identifier, configuration).await?;
    }
    match &status {
        Some(status) => put_zonal_autoshift_status(ctx, region, &identifier, status).await?,
        None if practice_run.is_none() => {
            read_managed_resource(ctx, region, &identifier).await?;
        }
        None => {}
    }
    Ok(Created::default())
}

/// Apply a CHANGED declaration to the configuration the stack put in force, through the calls
/// that change each half of it on the resource ARC already holds.
///
/// The resource the configuration is FOR is create-only
/// ([`super::super::template::name_is_create_only`] reads it off the name property), so a
/// declaration naming another resource replaces this one instead of reaching here: what a
/// change carries is the two records.
///
/// The order is the create's, for the same reason and in both directions: a status the
/// declaration DISABLES is withdrawn first, so that a practice run configuration the
/// declaration no longer states can be taken away; a status it ENABLES is written last, so
/// the configuration it rests on is already in place.
pub(super) async fn update_zonal_autoshift_configuration(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Created, Refusal> {
    let identifier = declared_resource_identifier(resource, declared)?;
    let practice_run = declared_practice_run_configuration(declared)?;
    let status = declared_status(declared, ZONAL_AUTOSHIFT_STATUS_PROPERTY);
    if status.as_deref() == Some(DISABLED) {
        put_zonal_autoshift_status(ctx, region, &identifier, DISABLED).await?;
    }
    // Whether ARC holds a configuration for the resource decides which call applies the
    // declared one: the create is refused for a resource that already has one, and the
    // update for a resource that has none.
    let held = read_managed_resource(ctx, region, &identifier).await?;
    let holds_configuration = held.get(PRACTICE_RUN_CONFIGURATION_MEMBER).is_some();
    match (&practice_run, holds_configuration) {
        (Some(configuration), false) => {
            create_practice_run_configuration(ctx, region, &identifier, configuration).await?;
        }
        (Some(configuration), true) => {
            call_arc(
                ctx,
                region,
                UPDATE_PRACTICE_RUN_CONFIGURATION,
                "PATCH",
                &one_resource_uri(CONFIGURATION_URI, &identifier),
                Some(configuration),
            )
            .await?;
        }
        // A declaration that no longer states the configuration asks for the resource to
        // hold none, which is what the delete of one does.
        (None, true) => {
            delete_practice_run_configuration(ctx, region, &identifier).await?;
        }
        (None, false) => {}
    }
    if status.as_deref() == Some(ENABLED) {
        put_zonal_autoshift_status(ctx, region, &identifier, ENABLED).await?;
    }
    Ok(Created::default())
}

/// Take the configuration a stack put in force back off the resource: the authorization the
/// stack granted is withdrawn (`DISABLED`, the status a resource no caller has enabled
/// autoshift for carries) and the practice run configuration the stack created is deleted —
/// in that order, because ARC refuses to delete the configuration zonal autoshift rests on.
///
/// A resource ARC no longer manages is already in the state the delete asks for, and so is
/// one holding no configuration: the delete of a configuration ARC does not hold leaves that
/// service as it was.
pub(super) async fn delete_zonal_autoshift_configuration(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let identifier = declared_resource_identifier(resource, &resource.properties)?;
    match put_zonal_autoshift_status(ctx, region, &identifier, DISABLED).await {
        Ok(()) => {}
        Err(refusal) if no_such_managed_resource(&refusal) => return Ok(()),
        Err(refusal) => return Err(refusal),
    }
    // Only a configuration this resource's own declaration asked for is taken away: a
    // resource whose practice runs another client configured is not this stack's to
    // un-configure.
    if declared_practice_run_configuration(&resource.properties)?.is_none() {
        return Ok(());
    }
    delete_practice_run_configuration(ctx, region, &identifier).await
}

/// The configuration as ARC reports it, for drift detection: the records
/// `GetManagedResource` answers for this resource's identifier, under the property names the
/// type declares them with — so the two documents a drift detection compares are in one
/// spelling and a configuration in step with its template is never reported as modified.
///
/// A resource ARC no longer manages reports as deleted (`None`).
pub(super) async fn describe_zonal_autoshift_configuration(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Option<Value>, Refusal> {
    let identifier = declared_resource_identifier(resource, &resource.properties)?;
    let Some(reported) = reported_managed_resource(ctx, region, &identifier).await? else {
        return Ok(None);
    };
    let mut properties = Map::new();
    properties.insert(
        RESOURCE_IDENTIFIER_PROPERTY.to_string(),
        Value::String(identifier),
    );
    if let Some(status) = reported.get(ZONAL_AUTOSHIFT_STATUS_MEMBER) {
        properties.insert(ZONAL_AUTOSHIFT_STATUS_PROPERTY.to_string(), status.clone());
    }
    if let Some(configuration) = reported.get(PRACTICE_RUN_CONFIGURATION_MEMBER) {
        properties.insert(
            PRACTICE_RUN_CONFIGURATION_PROPERTY.to_string(),
            upper_initialled(configuration, 0)?,
        );
    }
    Ok(Some(Value::Object(properties)))
}

// ---------------------------------------------------------------------------
// AWS::ARCZonalShift::AutoshiftObserverNotificationStatus
// ---------------------------------------------------------------------------

/// Put the autoshift observer notification status an
/// `AWS::ARCZonalShift::AutoshiftObserverNotificationStatus` declares in force for the
/// account, so a client that deployed the stack and then calls
/// `arc-zonal-shift get-autoshift-observer-notification-status` reads the declared value
/// rather than the un-opted-in default.
///
/// The one call takes the status and nothing else, and it is documented idempotent, so it is
/// this type's create and its update alike: the account holds one setting, and a second
/// declaration of the type names that same setting rather than making another.
///
/// The account holds ONE setting, and what this resource IS is that account's OPT-IN to
/// autoshift observer notification: `ENABLED` is what widens the EventBridge pattern to all
/// autoshifts, and `DISABLED` is the value an account that never set one reports — which is
/// why the type's schema states the opted-in value alone for its `Status`
/// ([`crate::state::property_validation::enum_properties`]) and why the resource's DELETION is
/// what puts the un-opted-in value back.
///
/// So the resource EXISTS exactly while the setting is `ENABLED`, and an account whose setting
/// is already `ENABLED` already HOLDS it: a create over that one would report a resource the
/// stack took over rather than created, which is the refusal CloudFormation itself words for a
/// resource whose identifier is already in use — the same position the private registry's
/// signing configuration is in
/// ([`super::data_and_storage::ecr_signing_configurations`]).
///
/// A status the type's schema does not state is refused before any of this, by the stage that
/// holds a declaration to the type's schema; one outside ARC's own enum is that service's
/// `ValidationException`, reported as the failure of this resource — never checked here,
/// because the authority on which values the setting takes is the service that holds it.
pub(super) async fn create_autoshift_observer_notification_status(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    if held_observer_notification_status(ctx, region).await?.as_deref() == Some(ENABLED) {
        return Err(already_in_use(resource));
    }
    put_observer_notification_status(ctx, region, resource, &resource.properties).await
}

/// Apply a CHANGED declaration to the account's setting, through the same one call: see
/// [`create_autoshift_observer_notification_status`].
pub(super) async fn update_autoshift_observer_notification_status(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Created, Refusal> {
    put_observer_notification_status(ctx, region, resource, declared).await
}

/// Take the account's setting back to the value it had before any stack declared it:
/// `DISABLED`, the status this service documents for an account that never set one — the
/// position `AWS::SSM::ServiceSetting`'s reset is in. The setting itself cannot be removed:
/// the account always holds one, so this is what deleting the resource means.
pub(super) async fn delete_autoshift_observer_notification_status(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
) -> Result<(), Refusal> {
    put_observer_notification_status_value(ctx, region, DISABLED).await?;
    Ok(())
}

/// The setting as ARC reports it, for drift detection: the status
/// `GetAutoshiftObserverNotificationStatus` answers, under the property name the type
/// declares it with. The account always holds a setting, so there is no not-found answer to
/// report the resource deleted on.
pub(super) async fn describe_autoshift_observer_notification_status(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
) -> Result<Option<Value>, Refusal> {
    let mut properties = Map::new();
    if let Some(status) = held_observer_notification_status(ctx, region).await? {
        properties.insert(STATUS_PROPERTY.to_string(), Value::String(status));
    }
    Ok(Some(Value::Object(properties)))
}

/// The status the account's setting is in right now, as ARC answers it — the one read behind
/// the create's own probe and the drift report, so neither can judge the account's state
/// differently. `None` where the answer carries no status at all.
async fn held_observer_notification_status(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
) -> Result<Option<String>, Refusal> {
    let answered = call_arc(
        ctx,
        region,
        GET_OBSERVER_NOTIFICATION_STATUS,
        "GET",
        AUTOSHIFT_OBSERVER_NOTIFICATION_URI,
        None,
    )
    .await?;
    Ok(answered.get(STATUS_MEMBER).and_then(scalar_text))
}

// ---------------------------------------------------------------------------
// The calls and the readings both halves share
// ---------------------------------------------------------------------------

/// The one call both the create and the update of the account's setting make: the declared
/// status put in force.
///
/// A declaration stating no status at all describes no setting to put in force, so it is
/// refused naming the property rather than sent as a call this provider guessed the value of.
async fn put_observer_notification_status(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Created, Refusal> {
    let Some(status) = declared_status(declared, STATUS_PROPERTY) else {
        return Err(missing_property(resource, STATUS_PROPERTY));
    };
    put_observer_notification_status_value(ctx, region, &status).await?;
    Ok(Created::default())
}

/// `UpdateAutoshiftObserverNotificationStatus` with one status.
async fn put_observer_notification_status_value(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    status: &str,
) -> Result<Value, Refusal> {
    let mut request = Map::new();
    request.insert(STATUS_MEMBER.to_string(), Value::String(status.to_string()));
    call_arc(
        ctx,
        region,
        UPDATE_OBSERVER_NOTIFICATION_STATUS,
        "PUT",
        AUTOSHIFT_OBSERVER_NOTIFICATION_URI,
        Some(&Value::Object(request)),
    )
    .await
}

/// `CreatePracticeRunConfiguration` for one managed resource, with the declared configuration
/// as that call's own members: the call takes the resource's identifier beside the
/// configuration's members themselves rather than inside a wrapper, which is what
/// [`declared_practice_run_configuration`] produces.
async fn create_practice_run_configuration(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    identifier: &str,
    configuration: &Value,
) -> Result<(), Refusal> {
    let mut request = configuration
        .as_object()
        .cloned()
        .unwrap_or_else(Map::new);
    request.insert(
        RESOURCE_IDENTIFIER_MEMBER.to_string(),
        Value::String(identifier.to_string()),
    );
    call_arc(
        ctx,
        region,
        CREATE_PRACTICE_RUN_CONFIGURATION,
        "POST",
        CONFIGURATION_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    Ok(())
}

/// `DeletePracticeRunConfiguration` for one managed resource, reading a resource ARC no
/// longer manages as already in the state the delete asks for.
async fn delete_practice_run_configuration(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    identifier: &str,
) -> Result<(), Refusal> {
    match call_arc(
        ctx,
        region,
        DELETE_PRACTICE_RUN_CONFIGURATION,
        "DELETE",
        &one_resource_uri(CONFIGURATION_URI, identifier),
        None,
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if no_such_managed_resource(&refusal) => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// `UpdateZonalAutoshiftConfiguration` with one status for one managed resource.
async fn put_zonal_autoshift_status(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    identifier: &str,
    status: &str,
) -> Result<(), Refusal> {
    let mut request = Map::new();
    request.insert(
        ZONAL_AUTOSHIFT_STATUS_MEMBER.to_string(),
        Value::String(status.to_string()),
    );
    call_arc(
        ctx,
        region,
        UPDATE_ZONAL_AUTOSHIFT_CONFIGURATION,
        "PUT",
        &one_resource_uri(MANAGED_RESOURCES_URI, identifier),
        Some(&Value::Object(request)),
    )
    .await?;
    Ok(())
}

/// The managed resource ARC reports for one identifier — the read a deployment makes to
/// decide which call applies a declared practice run configuration, and to establish that
/// the resource it is configuring exists at all. That service's own refusal of the read is
/// this resource's failure: there is no configuration to report for a resource ARC does not
/// manage.
async fn read_managed_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    identifier: &str,
) -> Result<Value, Refusal> {
    call_arc(
        ctx,
        region,
        GET_MANAGED_RESOURCE,
        "GET",
        &one_resource_uri(MANAGED_RESOURCES_URI, identifier),
        None,
    )
    .await
}

/// The same read for a REPORT rather than for a deployment: `None` where ARC manages no
/// resource under the identifier, which is a configuration that is gone rather than a
/// failure. One body behind both, so the two cannot judge that service's state differently.
async fn reported_managed_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    identifier: &str,
) -> Result<Option<Value>, Refusal> {
    match read_managed_resource(ctx, region, identifier).await {
        Ok(answered) => Ok(Some(answered)),
        Err(refusal) if no_such_managed_resource(&refusal) => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// One operation of that service, on the URI its own `@http` binding declares.
async fn call_arc(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    operation: &str,
    method: &'static str,
    uri: &str,
    body: Option<&Value>,
) -> Result<Value, Refusal> {
    call_rest_json_named(
        ctx,
        ARC_ZONAL_SHIFT_SIGNING_NAME,
        region,
        operation,
        method,
        uri,
        body,
    )
    .await
}

/// The URI one resource is addressed at under `collection`: the `resourceIdentifier`
/// `@httpLabel` escaped as a single path segment ([`percent_encoded`]) so an ARN's own `:`
/// and `/` address one resource rather than another path.
fn one_resource_uri(collection: &str, identifier: &str) -> String {
    format!("{collection}/{}", percent_encoded(identifier))
}

/// Whether a refusal says ARC holds no managed resource of this account under the identifier
/// the call named: the read's own 404, and the 403 the calls whose authorization is decided
/// before the target is resolved answer for one. Judged on the CODE alone.
fn no_such_managed_resource(refusal: &Refusal) -> bool {
    refusal.code == ARC_RESOURCE_NOT_FOUND || refusal.code == ARC_ACCESS_DENIED
}

/// The managed resource one declaration names, as the identifier every call of that service
/// takes: the `ResourceIdentifier` the declaration states.
///
/// A declaration stating none names no resource to configure at all, so it is refused naming
/// the property — which is the refusal CloudFormation's own validation answers for a property
/// a type requires — rather than sent as a call built around a generated name no resource of
/// that service carries. The resource's own record is read where the change being applied
/// does not state it, since the identifier is create-only and so is the one it was created
/// under.
fn declared_resource_identifier(
    resource: &StoredResource,
    declared: &Value,
) -> Result<String, Refusal> {
    declared
        .get(RESOURCE_IDENTIFIER_PROPERTY)
        .and_then(scalar_text)
        .or_else(|| {
            resource
                .properties
                .get(RESOURCE_IDENTIFIER_PROPERTY)
                .and_then(scalar_text)
        })
        .ok_or_else(|| missing_property(resource, RESOURCE_IDENTIFIER_PROPERTY))
}

/// The practice run configuration a declaration states, as the MEMBERS the create and the
/// update take it as ([`camel_cased`]), or `None` where it states none.
///
/// A declaration stating something that is not a structure at all states no configuration:
/// it is passed through as it came, so the owning operation's own validation is what refuses
/// it rather than this provider dropping it.
fn declared_practice_run_configuration(declared: &Value) -> Result<Option<Value>, Refusal> {
    let Some(configuration) = declared
        .get(PRACTICE_RUN_CONFIGURATION_PROPERTY)
        .filter(|value| !value.is_null())
    else {
        return Ok(None);
    };
    Ok(Some(camel_cased(configuration, 0)?))
}

/// One declared status, as the text its enum member takes; `None` where the declaration
/// states none. The VALUE is the declaration's own: which values the enum admits is the
/// owning service's to decide, and its refusal of one outside them is what fails the
/// resource.
fn declared_status(declared: &Value, property: &str) -> Option<String> {
    declared
        .get(property)
        .filter(|value| !value.is_null())
        .and_then(scalar_text)
}

/// The refusal a declaration missing a property its type requires is reported with: the code
/// CloudFormation's own template validation answers, naming the property and the type.
fn missing_property(resource: &StoredResource, property: &str) -> Refusal {
    Refusal {
        code: INVALID_PROPERTY_CODE.to_string(),
        message: format!(
            "{} declares no {property}",
            resource.resource_type
        ),
    }
}
