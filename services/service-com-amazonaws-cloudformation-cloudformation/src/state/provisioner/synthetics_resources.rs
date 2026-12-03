// SPDX-License-Identifier: CC0-1.0

//! The Amazon CloudWatch Synthetics resources a stack declares: the CANARY an
//! `AWS::Synthetics::Canary` declares and the GROUP an `AWS::Synthetics::Group` declares,
//! each created in that service through its own API — `CreateCanary` and `CreateGroup` —
//! read back through `GetCanary`/`GetGroup` and removed by `DeleteCanary`/`DeleteGroup`.
//!
//! One file of [`super`]'s concern, beside the other families' arms: both types are of one
//! owning service, and the identifiers each of them publishes are values only that service
//! can draw — the canary's `Id` is a UUID it mints, its `State` is the lifecycle state it
//! reports, and the group's `Id` is the short token its ARN is built around — so both arms
//! live together here and every value they publish is read off that service's own answer
//! rather than computed.
//!
//! Each type's NAME is the handle every call of that service on the resource takes
//! (`GET /canary/{Name}`, `GET /group/{GroupIdentifier}`) and is what each type's `Ref`
//! returns, so the physical id is the one CloudFormation's naming rules already compute
//! ([`super::super::template::naming_rules`]) and neither arm assigns one.

use super::*;

use ::std::io::Write as _;

// The one wording of what a provider reports for a resource that did not reach the state its
// owning service serves it from, held beside the wait it ends
// ([`super::lifecycle_progress`]) so no arm words that report differently.
use super::lifecycle_progress::unstabilised_reason;

/// The CloudFormation type names of the two resources provisioned here. Held beside the arms
/// that provision them, so the catalogue of declarable types, the naming rules and this
/// module cannot name the same type differently.
pub(in crate::state) const SYNTHETICS_CANARY: &str = "AWS::Synthetics::Canary";
pub(in crate::state) const SYNTHETICS_GROUP: &str = "AWS::Synthetics::Group";

/// Amazon CloudWatch Synthetics' signing name, from its model (`sigv4Name: synthetics`),
/// which speaks `restJson1`.
const SYNTHETICS_SIGNING_NAME: &str = "synthetics";

/// The URI bindings of the calls these arms make
/// (`smithy_query(operation="CreateCanary,GetCanary,DeleteCanary,StartCanary,StopCanary,\
/// CreateGroup,GetGroup,DeleteGroup")`): the two collection URIs, and the per-resource URIs
/// built from them ([`canary_uri`], [`group_uri`]).
const CANARIES_URI: &str = "/canary";
const GROUPS_URI: &str = "/group";

/// The member `CreateCanary` and `GetCanary` carry the canary in, and the one
/// `CreateGroup` and `GetGroup` carry the group in.
const CANARY_MEMBER: &str = "Canary";
const GROUP_MEMBER: &str = "Group";

/// The `CanaryState` members this module branches on, as that enum spells them
/// (`smithy_query(query="shape",shape="CanaryState")`).
const CANARY_CREATING: &str = "CREATING";
const CANARY_READY: &str = "READY";
const CANARY_RUNNING: &str = "RUNNING";
const CANARY_STOPPED: &str = "STOPPED";
const CANARY_ERROR: &str = "ERROR";

/// The error code Synthetics answers for a group whose name is already taken
/// (`CreateGroup` -> `ConflictException`, 409: "The names for all groups in your account,
/// across all Regions, must be unique").
const SYNTHETICS_CONFLICT: &str = "ConflictException";

/// The property that selects whether the canary's Lambda function and layers go with it when
/// the stack deletes the canary, which is `DeleteCanary`'s own `deleteLambda` query
/// parameter.
const DELETE_LAMBDA_RESOURCES: &str = "DeleteLambdaResourcesOnCanaryDeletion";

/// The property that asks for the canary to be STARTED once it has been created, which is no
/// member of `CreateCanary` at all: it is the `StartCanary` call the provider makes once that
/// service reports the canary up ([`canary_readiness`]).
const START_AFTER_CREATION: &str = "StartCanaryAfterCreation";

/// Every property `AWS::Synthetics::Canary` publishes, which is what a declaration may
/// state: a property no arm here maps onto a call of that service is refused rather than
/// dropped silently ([`refuse_unmapped_properties`]).
///
/// Source: AWS's CloudFormation resource reference for the type. `VisualReference` and
/// `DryRunAndUpdate` are deliberately NOT here: neither is a member of `CreateCanary`, both
/// reach a canary through `UpdateCanary`, and a declaration stating one is refused rather
/// than reported as applied.
const CANARY_PROPERTIES: &[&str] = &[
    "Name",
    "Code",
    "ArtifactS3Location",
    "ArtifactConfig",
    "ExecutionRoleArn",
    "RuntimeVersion",
    "Schedule",
    "RunConfig",
    "SuccessRetentionPeriod",
    "FailureRetentionPeriod",
    START_AFTER_CREATION,
    "ProvisionedResourceCleanup",
    DELETE_LAMBDA_RESOURCES,
    "BrowserConfigs",
    "VPCConfig",
    "Tags",
];

/// The canary properties that are members of `CreateCanary`, as (property, member).
///
/// Source: that operation's own input members against the property names the type publishes.
/// Most are spelled identically on both sides; the three that are not are the two retention
/// periods, which the API spells with the unit it counts them in
/// (`SuccessRetentionPeriodInDays`), and the VPC configuration, which the type spells with
/// the acronym in upper case (`VPCConfig` against `VpcConfig`). The name is not here because
/// it is the one member CloudFormation decides, the code because the type states the script
/// itself where the API takes a package ([`canary_code`]), the schedule because one of its
/// members is typed differently on the two sides ([`canary_schedule`]), and the tags because
/// they are a set the declaration and the stack both contribute to
/// ([`create_synthetics_canary`]).
const CANARY_CREATE_MEMBERS: &[(&str, &str)] = &[
    ("ArtifactS3Location", "ArtifactS3Location"),
    ("ArtifactConfig", "ArtifactConfig"),
    ("ExecutionRoleArn", "ExecutionRoleArn"),
    ("RuntimeVersion", "RuntimeVersion"),
    ("RunConfig", "RunConfig"),
    ("ProvisionedResourceCleanup", "ProvisionedResourceCleanup"),
    ("BrowserConfigs", "BrowserConfigs"),
    ("SuccessRetentionPeriod", "SuccessRetentionPeriodInDays"),
    ("FailureRetentionPeriod", "FailureRetentionPeriodInDays"),
    ("VPCConfig", "VpcConfig"),
];

/// Every member the type's `Code` property publishes, and the ones that are members of
/// `CanaryCodeInput`, as (property, member).
///
/// `S3ObjectVersion` is the one member the two sides spell differently (`S3Version`).
/// `Script` is not a member of that structure at all — the API takes a deployment PACKAGE
/// (`ZipFile`) where the type takes the script text — so it is packaged
/// ([`script_package`]); and `SourceLocationArn` is the layer ARN that service assigns,
/// which is answered by a read rather than sent to a create, so a declaration stating it
/// states what it will read back and nothing is sent for it.
const CODE_PROPERTIES: &[&str] = &[
    "Handler",
    "S3Bucket",
    "S3Key",
    "S3ObjectVersion",
    "Script",
    "SourceLocationArn",
    "Dependencies",
];
const CODE_MEMBERS: &[(&str, &str)] = &[
    ("Handler", "Handler"),
    ("S3Bucket", "S3Bucket"),
    ("S3Key", "S3Key"),
    ("S3ObjectVersion", "S3Version"),
    ("Dependencies", "Dependencies"),
];

/// The members the type's `Schedule` property publishes, which are `CanaryScheduleInput`'s
/// own — with `DurationInSeconds` declared as a STRING by the type and taken as a long by the
/// API, which is why the structure is built member by member rather than passed through.
const SCHEDULE_PROPERTIES: &[&str] = &["Expression", "DurationInSeconds", "RetryConfig"];

/// The schedule members that travel as they came ([`canary_schedule`] normalises the third).
const SCHEDULE_MEMBERS: &[(&str, &str)] =
    &[("Expression", "Expression"), ("RetryConfig", "RetryConfig")];

/// Every property `AWS::Synthetics::Group` publishes: its name, which CloudFormation decides,
/// and the tags the declaration and the stack both contribute to.
const GROUP_PROPERTIES: &[&str] = &["Name", "Tags"];

/// The attributes the canary publishes, as (attribute, member of the answered `Canary`).
///
/// `Id` is the UUID Synthetics mints for the canary, which no name could compute; the state
/// and the layer ARN travel one level down in that answer and are read beside it
/// ([`canary_attributes`]).
const CANARY_ANSWERED_ATTRIBUTES: &[(&str, &str)] = &[("Id", "Id"), ("Arn", "Arn")];

/// The attributes the group publishes, as (attribute, member of the answered `Group`): the
/// `Id` Synthetics minted — the type's one published `Fn::GetAtt` attribute — beside the ARN
/// it built around that id, which is what every tag call of that service on a group takes.
const GROUP_ATTRIBUTES: &[(&str, &str)] = &[("Id", "Id"), ("Arn", "Arn")];

/// The attribute the type publishes for the layer that service stored the script in, and the
/// member of the answered `Canary.Code` it is read off: the type publishes it under the dotted
/// path the declaration spells it at.
const SOURCE_LOCATION_ATTRIBUTE: &str = "Code.SourceLocationArn";

/// The attribute the canary's lifecycle STATE is published as, which `Fn::GetAtt` reads.
const STATE_ATTRIBUTE: &str = "State";

/// Create the canary an `AWS::Synthetics::Canary` declares, and report the identity and the
/// state Synthetics answered for it — so a client that deployed the stack and then calls
/// `GetCanary`, `StartCanary` or `AssociateResource` reaches the canary the template
/// described rather than one that was never created.
///
/// The canary is created under the name CloudFormation decided (its physical id — the handle
/// every call of that service on a canary takes), carrying the members the declaration states
/// under the names `CreateCanary` takes them as, its code as the package that call takes
/// ([`canary_code`]) and its schedule with the one member the two sides type differently
/// normalised ([`canary_schedule`]). Synthetics' own validation is what judges those values:
/// a runtime version it does not publish, or a malformed artifact location, leaves the stack
/// `CREATE_FAILED` rather than a canary configured differently from the template.
///
/// The canary carries the tags the declaration asks for beside the ones CloudFormation gives
/// the resource ([`tags_of`]), as the tag MAP `CreateCanary`'s own `Tags` member takes.
///
/// `CreateCanary` answers the canary `CREATING`, a state in which it runs nothing, so the
/// resource's creation is held open until that service reports it up
/// ([`canary_readiness`]).
pub(super) async fn create_synthetics_canary(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, CANARY_PROPERTIES)?;
    let properties = &resource.properties;
    let mut request = Map::new();
    request.insert(
        "Name".to_string(),
        Value::String(resource.physical_resource_id.clone()),
    );
    if let Some(declared) = properties.as_object() {
        copy_members(declared, CANARY_CREATE_MEMBERS, &mut request);
    }
    request.insert("Code".to_string(), canary_code(resource)?);
    request.insert("Schedule".to_string(), canary_schedule(resource)?);
    let tags = tags_of(properties, propagated);
    if !tags.is_empty() {
        request.insert("Tags".to_string(), Value::Object(tags_as_map(&tags)));
    }
    let answered = call_synthetics(
        ctx,
        region,
        "CreateCanary",
        "POST",
        CANARIES_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    let canary = answered.get(CANARY_MEMBER).cloned().unwrap_or(Value::Null);
    let attributes = canary_attributes(&canary);
    if !attributes.contains_key("Id") {
        // The create answered 2xx without the id its output models. Nothing reports an
        // identity nothing minted, so this is reported as a failure rather than recorded as a
        // resource whose published id this module invented.
        return Err(Refusal {
            code: UNIDENTIFIED_FAILURE.to_string(),
            message: "CreateCanary answered no Canary Id".to_string(),
        });
    }
    Ok(Created::attributes(attributes))
}

/// Create the group an `AWS::Synthetics::Group` declares, and report the `Id` Synthetics
/// minted for it — so a client that deployed the stack and then calls `GetGroup`,
/// `ListGroups` or `AssociateResource` reaches the group the template described.
///
/// A group is created with no member: "when you create a group, it is replicated across
/// Amazon Web Services Regions", and the canaries in it come from that service's own
/// `AssociateResource`, so the create carries the name and the tags and nothing else.
///
/// "The names for all groups in your account, across all Regions, must be unique", so a
/// second stack asking for a name a group already holds is refused by that service — and
/// that collision is reported as the resource HANDLER's own sentence for one
/// ([`already_in_use`]), which is the same sentence the pre-deployment existence check
/// reports.
pub(super) async fn create_synthetics_group(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, GROUP_PROPERTIES)?;
    let mut request = Map::new();
    request.insert(
        "Name".to_string(),
        Value::String(resource.physical_resource_id.clone()),
    );
    let tags = tags_of(&resource.properties, propagated);
    if !tags.is_empty() {
        request.insert("Tags".to_string(), Value::Object(tags_as_map(&tags)));
    }
    let answered = call_synthetics(
        ctx,
        region,
        "CreateGroup",
        "POST",
        GROUPS_URI,
        Some(&Value::Object(request)),
    )
    .await
    .map_err(|refusal| match refusal.code == SYNTHETICS_CONFLICT {
        true => already_in_use(resource),
        false => refusal,
    })?;
    let group = answered.get(GROUP_MEMBER).cloned().unwrap_or(Value::Null);
    let attributes = reported_attributes(&group, GROUP_ATTRIBUTES);
    if !attributes.contains_key("Id") {
        return Err(Refusal {
            code: UNIDENTIFIED_FAILURE.to_string(),
            message: "CreateGroup answered no Group Id".to_string(),
        });
    }
    Ok(Created::attributes(attributes))
}

/// Whether the canary this provisioner created has reached a state Synthetics runs it from.
///
/// "`CreateCanary` … the canary is created in the `CREATING` state" and runs nothing in it,
/// so the resource's creation is finished once that service reports the canary out of it —
/// `READY` for a canary that was not asked to start, and `RUNNING` for one that was. A canary
/// that service settled in `ERROR` is not coming up, so the resource's creation fails on the
/// reason it reported rather than waiting the window out.
///
/// `StartCanaryAfterCreation` is no member of `CreateCanary`: it is the `StartCanary` call a
/// client makes once the canary is `READY`, which is what this makes — made ONCE, whichever
/// pass of the walk gets there first, because that service refuses the second start of a canary
/// that is already running. The readiness of one resource is asked for as often as the wait on
/// it is advanced, so a refused start is judged on the state that service reports AFTERWARDS
/// rather than taken for the provider's failure: a canary the refusal left out of `READY` was
/// started, and only one still resting there was not started at all.
pub(super) async fn canary_readiness(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
    declared: Option<&Value>,
) -> Result<Readiness, Refusal> {
    let Some(reported) = reported_canary_state(ctx, region, physical_resource_id).await? else {
        // The canary the create answered for is gone: nothing is going to bring it up.
        return Ok(Readiness::Failed(unstabilised_reason(
            SYNTHETICS_CANARY,
            physical_resource_id,
            None,
        )));
    };
    if reported.state != CANARY_READY || !starts_after_creation(declared) {
        return Ok(readiness_of(&reported, physical_resource_id));
    }
    match start_canary(ctx, region, physical_resource_id).await {
        Ok(()) => Ok(Readiness::Ready),
        Err(refusal) => {
            // The start this probe's own read admitted was refused, so something moved the
            // canary between the two calls: this readiness question is asked again on every
            // pass of the stabilisation walk, two passes that both find the canary `READY`
            // both ask for the start, and that service resolves concurrent starts of one
            // canary to a single winner — refusing the loser the conflict of a canary that is
            // already running. What decides is therefore the state that service reports NOW,
            // which is the whole evidence about the canary: one no longer resting in `READY`
            // was started, by this pass or by the one beside it, and is judged exactly as it
            // would have been without this call; the refusal stands only where that service
            // still has the canary resting there, which is a start that did not happen.
            let settled = reported_canary_state(ctx, region, physical_resource_id).await;
            Ok(match settled {
                Ok(Some(settled)) if settled.state != CANARY_READY => {
                    readiness_of(&settled, physical_resource_id)
                }
                // A canary that service no longer holds means the same thing here as it does
                // to the read above: nothing is going to bring it up.
                Ok(None) => Readiness::Failed(unstabilised_reason(
                    SYNTHETICS_CANARY,
                    physical_resource_id,
                    None,
                )),
                // Still resting in `READY`, or a re-read that service did not answer: the
                // start is the only evidence in hand, so its refusal stands.
                Ok(Some(_)) | Err(_) => Readiness::Refused(refusal),
            })
        }
    }
}

/// What Synthetics reports about the canary's lifecycle: the state it holds the canary in and
/// the reason it states for that state, which are the two readings every judgement below is
/// made from. `None` for a canary that service no longer holds.
#[derive(Debug)]
struct ReportedCanary {
    state: String,
    state_reason: Option<String>,
}

/// The canary's lifecycle as that service reports it now ([`ReportedCanary`]).
async fn reported_canary_state(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> Result<Option<ReportedCanary>, Refusal> {
    let Some(canary) = held_canary(ctx, region, name).await? else {
        return Ok(None);
    };
    let status = canary.get("Status").cloned().unwrap_or(Value::Null);
    Ok(Some(ReportedCanary {
        state: reported_text(&status, "State").unwrap_or_default(),
        state_reason: reported_text(&status, "StateReason"),
    }))
}

/// What one reported lifecycle state says about the resource: that it is up, that it is not
/// coming up, or that it is still in flight.
///
/// Written once, because the state is read both before the start this provider may make and
/// after a refusal of it ([`canary_readiness`]), and one state cannot mean two things.
fn readiness_of(reported: &ReportedCanary, name: &str) -> Readiness {
    match reported.state.as_str() {
        // A canary resting where `CreateCanary` left it, one a client asked to start, and one
        // that has finished the run its schedule asked for are all up.
        CANARY_READY | CANARY_RUNNING | CANARY_STOPPED => Readiness::Ready,
        CANARY_ERROR => Readiness::Failed(unstabilised_reason(
            SYNTHETICS_CANARY,
            name,
            reported.state_reason.as_deref(),
        )),
        // `CREATING`, and every other state that service reports a canary in flight in.
        _ => Readiness::Pending(match reported.state.is_empty() {
            true => CANARY_CREATING.to_string(),
            false => reported.state.clone(),
        }),
    }
}

/// The attributes the canary publishes now that Synthetics reports it up: its `State`, which
/// was `CREATING` when the create answered, read off the canary again.
pub(super) async fn canary_ready_attributes(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<BTreeMap<String, String>, Refusal> {
    Ok(held_canary(ctx, region, physical_resource_id)
        .await?
        .map(|canary| canary_attributes(&canary))
        .unwrap_or_default())
}

/// The canary's configuration as Synthetics reports it, for drift detection, under the
/// property names the type declares — so a declared member is compared against the member of
/// the same name that service answers.
///
/// The SCALAR members only, which is the position every arm whose property is not a scalar is
/// in ([`super::drift`] documents it): a property the actual document does not carry is no
/// evidence of anything, so the code, the schedule, the run configuration and the tags are
/// left out rather than compared against a reading this arm would have to reshape.
///
/// A canary that read no longer holds was deleted, which for a READ is what
/// [`Provisioner::actual_configuration`] reports as `DELETED`.
pub(super) async fn describe_synthetics_canary(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    Ok(held_canary(ctx, region, physical_resource_id)
        .await?
        .map(|canary| reported_as_properties(&canary, CANARY_REPORTED_MEMBERS)))
}

/// The canary members reported as the properties of the same name
/// ([`describe_synthetics_canary`]).
const CANARY_REPORTED_MEMBERS: &[(&str, &str)] = &[
    ("Name", "Name"),
    ("ArtifactS3Location", "ArtifactS3Location"),
    ("ExecutionRoleArn", "ExecutionRoleArn"),
    ("RuntimeVersion", "RuntimeVersion"),
    ("ProvisionedResourceCleanup", "ProvisionedResourceCleanup"),
    ("SuccessRetentionPeriod", "SuccessRetentionPeriodInDays"),
    ("FailureRetentionPeriod", "FailureRetentionPeriodInDays"),
];

/// The group's configuration as Synthetics reports it, for drift detection: its NAME, which
/// is the one property of the type that service's own read answers.
///
/// `Tags` is not reported: the type publishes them as a `[{Key, Value}]` list while `GetGroup`
/// answers a map, and a property the actual document does not carry is not evidence of
/// anything ([`super::drift`]) — so a group's tags are never read as drift rather than
/// compared against a set shaped differently.
pub(super) async fn describe_synthetics_group(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Option<Value>, Refusal> {
    Ok(held_group(ctx, region, &resource.physical_resource_id)
        .await?
        .map(|group| reported_as_properties(&group, &[("Name", "Name")])))
}

/// Delete the canary a stack created, addressed by the name it was created under.
///
/// "You must stop the canary before deleting it": a canary Synthetics reports `RUNNING` is
/// stopped first, which is the pair of calls a client makes, so a stack whose canary was
/// started still deletes. A canary that service no longer holds is already in the state the
/// delete asks for, judged on its modelled not-found CODE.
///
/// Whether the canary's Lambda function and layers go with it is the `deleteLambda` parameter
/// of that call, which is what the type's `DeleteLambdaResourcesOnCanaryDeletion` property
/// selects ([`deletes_lambda_resources`]).
pub(super) async fn delete_synthetics_canary(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let name = &resource.physical_resource_id;
    let Some(canary) = held_canary(ctx, region, name).await? else {
        return Ok(());
    };
    let state = canary
        .get("Status")
        .and_then(|status| reported_text(status, "State"))
        .unwrap_or_default();
    if state == CANARY_RUNNING {
        stop_canary(ctx, region, name).await?;
    }
    let uri = format!(
        "{}?deleteLambda={}",
        canary_uri(name),
        deletes_lambda_resources(&resource.properties)
    );
    match call_synthetics(ctx, region, "DeleteCanary", "DELETE", &uri, None).await {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == RESOURCE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// Delete the group a stack created, addressed by the name it was created under — one of the
/// three forms `GroupIdentifier` takes ("the group name, the ARN, or the group ID").
///
/// A group that service no longer holds is already in the state the delete asks for, judged
/// on its modelled not-found CODE.
pub(super) async fn delete_synthetics_group(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let uri = group_uri(&resource.physical_resource_id);
    match call_synthetics(ctx, region, "DeleteGroup", "DELETE", &uri, None).await {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == RESOURCE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The attributes an answered `Canary` publishes: the `Id` Synthetics minted and the ARN it
/// keys the canary by, its lifecycle `State` and the ARN of the layer it stored the script
/// in, each read off that service's own answer because none of them is a value a naming rule
/// could compute.
fn canary_attributes(canary: &Value) -> BTreeMap<String, String> {
    let mut attributes = reported_attributes(canary, CANARY_ANSWERED_ATTRIBUTES);
    if let Some(state) = canary
        .get("Status")
        .and_then(|status| reported_text(status, "State"))
    {
        attributes.insert(STATE_ATTRIBUTE.to_string(), state);
    }
    if let Some(source) = canary
        .get("Code")
        .and_then(|code| reported_text(code, "SourceLocationArn"))
    {
        attributes.insert(SOURCE_LOCATION_ATTRIBUTE.to_string(), source);
    }
    attributes
}

/// The `CanaryCodeInput` the declaration's `Code` describes.
///
/// Its members are that structure's own but for one: the type takes the canary SCRIPT as
/// text, while the API takes the deployment PACKAGE the script is stored in, so a declared
/// script is archived into one ([`script_package`]). A member of `Code` no arm maps is
/// refused rather than dropped, exactly as an unmapped property of the resource is.
fn canary_code(resource: &StoredResource) -> Result<Value, Refusal> {
    let Some(Value::Object(declared)) = resource.properties.get("Code") else {
        return Err(Refusal {
            code: INVALID_REQUEST.to_string(),
            message: format!("{SYNTHETICS_CANARY} requires the Code property"),
        });
    };
    if let Some(member) = unmapped_property(declared, CODE_PROPERTIES) {
        return Err(Refusal {
            code: NOT_IMPLEMENTED.to_string(),
            message: format!(
                "this emulator does not apply the Code.{member} property of {SYNTHETICS_CANARY}"
            ),
        });
    }
    let mut code = Map::new();
    copy_members(declared, CODE_MEMBERS, &mut code);
    if let Some(script) = declared.get("Script").and_then(Value::as_str) {
        let handler = declared.get("Handler").and_then(Value::as_str).unwrap_or("");
        let runtime = declared_text(&resource.properties, "RuntimeVersion").unwrap_or_default();
        code.insert(
            "ZipFile".to_string(),
            Value::String(script_package(script, handler, &runtime)?),
        );
    }
    Ok(Value::Object(code))
}

/// The `CanaryScheduleInput` the declaration's `Schedule` describes — a REQUIRED member of
/// `CreateCanary`, so a declaration stating none is refused rather than sent incomplete.
///
/// Built member by member rather than passed through because the two sides TYPE one of them
/// differently: the type declares `DurationInSeconds` as a string while the API takes a long,
/// so a declared duration is sent as the number it names ([`whole_seconds`]).
fn canary_schedule(resource: &StoredResource) -> Result<Value, Refusal> {
    let Some(Value::Object(declared)) = resource.properties.get("Schedule") else {
        return Err(Refusal {
            code: INVALID_REQUEST.to_string(),
            message: format!("{SYNTHETICS_CANARY} requires the Schedule property"),
        });
    };
    if let Some(member) = unmapped_property(declared, SCHEDULE_PROPERTIES) {
        return Err(Refusal {
            code: NOT_IMPLEMENTED.to_string(),
            message: format!(
                "this emulator does not apply the Schedule.{member} property of \
                 {SYNTHETICS_CANARY}"
            ),
        });
    }
    let mut schedule = Map::new();
    copy_members(declared, SCHEDULE_MEMBERS, &mut schedule);
    if let Some(seconds) = declared.get("DurationInSeconds").and_then(whole_seconds) {
        schedule.insert("DurationInSeconds".to_string(), Value::from(seconds));
    }
    Ok(Value::Object(schedule))
}

/// A declared duration as the whole number of seconds an API long member takes, in either
/// spelling a template gives one: the number itself, or the text the type declares it as.
fn whole_seconds(declared: &Value) -> Option<i64> {
    match declared {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

/// Whether the declaration asks for the canary to be started once it is up
/// ([`START_AFTER_CREATION`]). A declaration that states nothing leaves the canary as
/// `CreateCanary` left it, which is that property's documented default.
fn starts_after_creation(declared: Option<&Value>) -> bool {
    declared
        .and_then(Value::as_object)
        .and_then(|properties| declared_flag(properties, START_AFTER_CREATION))
        .unwrap_or(false)
}

/// Whether the delete asks Synthetics to take the canary's Lambda function and layers with it
/// ([`DELETE_LAMBDA_RESOURCES`]), as `DeleteCanary`'s `deleteLambda` parameter — whose own
/// modelled default is `false`, which is what a declaration stating nothing gets.
fn deletes_lambda_resources(properties: &Value) -> bool {
    properties
        .as_object()
        .and_then(|properties| declared_flag(properties, DELETE_LAMBDA_RESOURCES))
        .unwrap_or(false)
}

/// The deployment package a declared `Code.Script` is stored in: one file holding the script,
/// under the folder structure and the file name the canary's own `Handler` and runtime name
/// ([`script_entry`]), in a .zip archive — then base64-encoded, because `CanaryCodeInput`'s
/// `ZipFile` is a blob and a JSON request carries a blob encoded.
///
/// Written with the maintained `zip` implementation rather than by hand, and held entirely in
/// memory: nothing is written to disk.
fn script_package(script: &str, handler: &str, runtime: &str) -> Result<String, Refusal> {
    let mut archive = ::zip::ZipWriter::new(::std::io::Cursor::new(Vec::new()));
    let options: ::zip::write::SimpleFileOptions = ::zip::write::SimpleFileOptions::default()
        .compression_method(::zip::CompressionMethod::Deflated);
    archive
        .start_file(script_entry(handler, runtime), options)
        .and_then(|()| archive.write_all(script.as_bytes()).map_err(Into::into))
        .and_then(|()| archive.finish().map(|cursor| cursor.into_inner()))
        .map(|bytes| ::aws_smithy_types::base64::encode(&bytes))
        .map_err(|error| Refusal {
            code: UNIDENTIFIED_FAILURE.to_string(),
            message: format!("the canary script could not be archived: {error}"),
        })
}

/// Where in the package the script goes.
///
/// `CanaryCodeInput` states the layout: "For Node.js canaries, the folder structure must be
/// `nodejs/node_modules/<myCanaryFilename.js>`" and "for Python canaries,
/// `python/<myCanaryFilename.py>`". The file's own name is the path part of the handler — "the
/// handler can be specified as `fileName.functionName`, or you can specify a folder where
/// canary scripts reside as `folder/fileName.functionName`" — so it is the handler up to its
/// LAST separator, and a handler that names no file at all leaves the one name a canary script
/// carries by default.
fn script_entry(handler: &str, runtime: &str) -> String {
    let stem = handler
        .rsplit_once('.')
        .map(|(path, _)| path)
        .unwrap_or(handler);
    let stem = match stem.is_empty() {
        true => DEFAULT_SCRIPT_STEM,
        false => stem,
    };
    match runtime.starts_with(PYTHON_RUNTIME_PREFIX) {
        true => format!("{PYTHON_SCRIPT_FOLDER}/{stem}.py"),
        false => format!("{NODE_SCRIPT_FOLDER}/{stem}.js"),
    }
}

/// The folders each runtime family's package carries its script in, and the file name a
/// handler that names none leaves ([`script_entry`]).
const NODE_SCRIPT_FOLDER: &str = "nodejs/node_modules";
const PYTHON_SCRIPT_FOLDER: &str = "python";
const DEFAULT_SCRIPT_STEM: &str = "index";

/// The prefix of the runtime names whose canaries are PYTHON canaries
/// (`syn-python-selenium-…`), which is what says which folder structure the package takes.
const PYTHON_RUNTIME_PREFIX: &str = "syn-python";

/// The canary a name addresses, as `GetCanary` reports it, or `None` for a canary Synthetics
/// does not hold — which that operation answers with its modelled `ResourceNotFoundException`.
async fn held_canary(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> Result<Option<Value>, Refusal> {
    match call_synthetics(ctx, region, "GetCanary", "GET", &canary_uri(name), None).await {
        Ok(answered) => Ok(answered.get(CANARY_MEMBER).cloned()),
        Err(refusal) if refusal.code == RESOURCE_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// The group an identifier addresses, as `GetGroup` reports it, or `None` for a group
/// Synthetics does not hold.
async fn held_group(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    identifier: &str,
) -> Result<Option<Value>, Refusal> {
    match call_synthetics(ctx, region, "GetGroup", "GET", &group_uri(identifier), None).await {
        Ok(answered) => Ok(answered.get(GROUP_MEMBER).cloned()),
        Err(refusal) if refusal.code == RESOURCE_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// Start the canary a name addresses, which is what a declared
/// [`START_AFTER_CREATION`] asks for.
async fn start_canary(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> Result<(), Refusal> {
    let uri = format!("{}/start", canary_uri(name));
    call_synthetics(ctx, region, "StartCanary", "POST", &uri, None)
        .await
        .map(|_| ())
}

/// Stop the canary a name addresses, which the delete makes first for a canary that is still
/// running.
async fn stop_canary(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> Result<(), Refusal> {
    let uri = format!("{}/stop", canary_uri(name));
    call_synthetics(ctx, region, "StopCanary", "POST", &uri, None)
        .await
        .map(|_| ())
}

/// The URI that addresses ONE canary: the `@httpLabel` every canary operation binds the name
/// to, percent-encoded as a non-greedy label is sent.
fn canary_uri(name: &str) -> String {
    format!("{CANARIES_URI}/{}", percent_encoded(name))
}

/// The URI that addresses ONE group, the same way.
fn group_uri(identifier: &str) -> String {
    format!("{GROUPS_URI}/{}", percent_encoded(identifier))
}

/// Call one operation of Amazon CloudWatch Synthetics on the `restJson1` wire its model
/// declares, naming the operation so a refusal carries the diagnostic that service's own SDK
/// would raise.
async fn call_synthetics(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    operation: &str,
    method: &'static str,
    uri: &str,
    request: Option<&Value>,
) -> Result<Value, Refusal> {
    call_rest_json_named(
        ctx,
        SYNTHETICS_SIGNING_NAME,
        region,
        operation,
        method,
        uri,
        request,
    )
    .await
}
