// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of Amazon GameLift Servers' game-hosting ESTATE: the six
//! `AWS::GameLift::*` types a template declares beside the build and the script that ship game
//! code ([`super::gamelift_resources`]). One file of [`super`]'s per-type arms and of its
//! catalogue, dispatched to by its `Provisioner::GameLiftEstate` variant, which carries which
//! of the six the declaration is ([`Resource`]).
//!
//! Each is created by that service's own call — `CreateAlias`, `CreateLocation`,
//! `CreateFleet`, `CreateGameSessionQueue`, `CreateMatchmakingRuleSet`,
//! `CreateMatchmakingConfiguration` — read back by its own `Describe…`/`ListLocations`,
//! changed by its own `Update…` where that service publishes one, and removed by its own
//! `Delete…`, on the awsJson1_1 wire that service's model declares. So a resource a stack
//! creates is the same resource a client's own call would have created, and that service's own
//! read reports it.
//!
//! ## What addresses one resource
//!
//! Two of the six take the identity that service MINTS: `CreateAlias` and `CreateFleet` take
//! no identifier and each answers the `alias-…`/`fleet-…` id it drew with the ARN built around
//! it, so the id it answered is the resource's physical id — the value that type's `Ref`
//! returns and the handle every later call on the resource takes
//! ([`super::super::template::identity_is_service_assigned`] names both types).
//!
//! The other four are addressed by the NAME their declaration states: a custom location's
//! `LocationName`, and a queue's, a rule set's and a matchmaking configuration's `Name`. That
//! name is the resource's physical id, and the one ARN each type publishes is that name under
//! the account and Region — which is why the naming rules compute it and this file reads it
//! back off that service's own record rather than recomputing it.
//!
//! ## What travels onto the call
//!
//! A declared property IS the member of the same name: that model spells every member of these
//! creates exactly as the resource type spells the property, with one exception a row names
//! (`InstanceRoleARN`, which that model spells `InstanceRoleArn`). A declared property no arm
//! maps onto the request is REFUSED rather than dropped ([`refuse_unmapped_properties`]), so a
//! stack never reports a resource configured with less than its declaration asked for.
//!
//! The tags CloudFormation gives a resource travel beside the declaration's own on the create
//! itself, as the `TagList` of `{Key, Value}` pairs each of those calls takes. A FLEET takes
//! none: that resource type publishes no `Tags` property, so there is no tag set for
//! CloudFormation to carry onto its create.

use super::*;

/// Which of the six game-hosting resources a declaration is, carried by the one `Provisioner`
/// variant these arms are reached through so the six share one set of arms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Resource {
    /// `AWS::GameLift::Alias`.
    Alias,
    /// `AWS::GameLift::Location`.
    Location,
    /// `AWS::GameLift::Fleet`.
    Fleet,
    /// `AWS::GameLift::GameSessionQueue`.
    GameSessionQueue,
    /// `AWS::GameLift::MatchmakingRuleSet`.
    MatchmakingRuleSet,
    /// `AWS::GameLift::MatchmakingConfiguration`.
    MatchmakingConfiguration,
}

/// The resource-type names of the six, which the registry of recognised types, the return-value
/// catalogue and the naming rules each key an entry by ([`super::super::template`] re-exports
/// them), re-exported here so an arm names the type it serves by the same const.
pub(in crate::state) use super::super::template::{
    GAMELIFT_ALIAS, GAMELIFT_FLEET, GAMELIFT_GAME_SESSION_QUEUE, GAMELIFT_LOCATION,
    GAMELIFT_MATCHMAKING_CONFIGURATION, GAMELIFT_MATCHMAKING_RULE_SET,
};

/// Which of the six a resource type is, or `None` for a type that is not one of this family's —
/// the catalogue [`super::provisioner_for`] falls through to.
pub(in crate::state) fn resource_of(resource_type: &str) -> Option<Resource> {
    match resource_type {
        GAMELIFT_ALIAS => Some(Resource::Alias),
        GAMELIFT_LOCATION => Some(Resource::Location),
        GAMELIFT_FLEET => Some(Resource::Fleet),
        GAMELIFT_GAME_SESSION_QUEUE => Some(Resource::GameSessionQueue),
        GAMELIFT_MATCHMAKING_RULE_SET => Some(Resource::MatchmakingRuleSet),
        GAMELIFT_MATCHMAKING_CONFIGURATION => Some(Resource::MatchmakingConfiguration),
        _ => None,
    }
}

/// Every `AWS::GameLift::*` game-hosting type, in one list: the catalogue of recognised types
/// and the catalogue of the types this emulator publishes return values for are each checked
/// against it, so a type this file registers is recognised at submit AND provisioned.
#[cfg(test)]
const EVERY_GAMELIFT_ESTATE_TYPE: &[&str] = &[
    GAMELIFT_ALIAS,
    GAMELIFT_LOCATION,
    GAMELIFT_FLEET,
    GAMELIFT_GAME_SESSION_QUEUE,
    GAMELIFT_MATCHMAKING_RULE_SET,
    GAMELIFT_MATCHMAKING_CONFIGURATION,
];

/// The property each taggable type publishes its tag set as, and the member each create takes
/// it as: the `TagList` of `Tag` structures whose members are spelled `Key`/`Value`
/// ([`UPPER_CASED_TAG`]).
const TAGS_PROPERTY: &str = "Tags";
const TAGS_MEMBER: &str = "Tags";

/// The error code that service answers for a resource it does not hold is the one the build
/// and script arms beside these already name ([`super::gamelift_resources::GAMELIFT_NOT_FOUND`]:
/// `NotFoundException`, "the requested resource was not found. The resource was either not
/// created yet or deleted"), and the wire these calls are made on is the one
/// [`super::gamelift_resources::call_gamelift`] writes — one service, one wire and one
/// not-found code, each spelled once.
use super::gamelift_resources::{call_gamelift, GAMELIFT_NOT_FOUND};

/// How one record is READ BACK out of that service: either a call that names the resource and
/// answers its record, or a LISTING the record is found in by the member carrying its name.
#[derive(Debug, Clone, Copy)]
enum Read {
    /// `DescribeAlias { AliasId }` -> `Alias`: the call takes the identifier and answers the
    /// record directly, refusing `NotFoundException` for one that service does not hold.
    One {
        operation: &'static str,
        request_member: &'static str,
        record_member: &'static str,
    },
    /// `DescribeFleetAttributes { FleetIds: [id] }` -> `FleetAttributes`: the call takes a LIST
    /// of identifiers and answers a list of records, from which the one whose `match_member`
    /// carries the identifier is this resource's. An identifier that service does not hold is
    /// simply absent from the page.
    InNamedList {
        operation: &'static str,
        request_member: &'static str,
        record_member: &'static str,
        match_member: &'static str,
    },
    /// `ListLocations { Filters: ["CUSTOM"] }` -> `Locations`: a listing the record is found
    /// in, for a resource that service publishes no read of ONE of — and for one whose named
    /// read REFUSES an identifier it does not hold, where asking for the whole set keeps a
    /// resource that is gone from being told apart from a malformed request.
    ///
    /// The request names no `Limit`, which is what makes ONE answer the whole set: every
    /// paginated read of that service pages only when a caller asks for a page size
    /// (`paginate`'s own rule — "absent means no page size, i.e. the whole tail"), so a
    /// resource past a page boundary cannot be missed here and reported as gone. A read that
    /// ever asked for a page would have to follow the `NextToken` it was answered.
    InListing {
        operation: &'static str,
        request: &'static [(&'static str, &'static str)],
        record_member: &'static str,
        match_member: &'static str,
    },
}

/// Everything one of the six types needs from these arms: the calls that make, change, read and
/// remove the resource, the members that travel onto them, and the identity and attributes the
/// stack publishes for it.
#[derive(Debug, Clone, Copy)]
struct Calls {
    /// That service's own create, and the member of its answer that carries the new record.
    create: &'static str,
    created_member: &'static str,
    /// The properties these arms MAP onto that create, as the member each pair names.
    create_members: &'static [(&'static str, &'static str)],
    /// The properties these arms map at all, which is what a declaration may state: a property
    /// the type publishes that no arm here maps is REFUSED rather than dropped
    /// ([`refuse_unmapped_properties`]), so a stack never reports a resource configured with
    /// less than its declaration asked for. A FLEET's capacity and scaling properties
    /// (`MinSize`, `MaxSize`, `DesiredEC2Instances`, `ScalingPolicies`, `ApplyCapacity`) are
    /// deliberately absent: CloudFormation applies those through that service's own
    /// `UpdateFleetCapacity` and `PutScalingPolicy`, which this emulator does not serve yet.
    mapped_properties: &'static [&'static str],
    /// Whether the create carries the tag set CloudFormation gives the resource — a type with
    /// no `Tags` property of its own takes none.
    takes_tags: bool,
    /// That service's own update, where it publishes one that reaches a changed declaration,
    /// with the members it takes beside the identifier it addresses the resource by.
    update: Option<&'static str>,
    update_members: &'static [(&'static str, &'static str)],
    /// That service's own delete, and the member every call that NAMES this resource addresses
    /// it by (an `AliasId`, a `LocationName`, a `FleetId`, a `Name`).
    delete: &'static str,
    identifier_member: &'static str,
    /// How one record is read back.
    read: Read,
    /// The member a record carries the identity that service MINTED in, and the attribute the
    /// type publishes it as — `None` for a type the declaration NAMES, whose physical id is
    /// that name.
    minted_id: Option<(&'static str, &'static str)>,
    /// The member a record carries its ARN in, and the attribute the type publishes it as.
    arn: (&'static str, &'static str),
    /// The scalar properties a reported record carries, as `(property, member)` pairs, for
    /// drift detection.
    reported: &'static [(&'static str, &'static str)],
    /// What this resource IS, for the one reason an arm has to say so: a create that answered
    /// no identity at all.
    kind: &'static str,
}

/// The ALIAS: "To create a fleet alias, specify an alias name, routing strategy, and optional
/// description", and `UpdateAlias` takes the `AliasId` that service minted with a new name,
/// description and routing strategy — the whole of what the type declares — so no property of
/// an alias replaces it.
const ALIAS_CALLS: Calls = Calls {
    create: "CreateAlias",
    created_member: "Alias",
    create_members: &[
        ("Description", "Description"),
        ("Name", "Name"),
        ("RoutingStrategy", "RoutingStrategy"),
    ],
    mapped_properties: &["Description", "Name", "RoutingStrategy", TAGS_PROPERTY],
    takes_tags: true,
    update: Some("UpdateAlias"),
    update_members: &[
        ("Description", "Description"),
        ("Name", "Name"),
        ("RoutingStrategy", "RoutingStrategy"),
    ],
    delete: "DeleteAlias",
    identifier_member: "AliasId",
    read: Read::One {
        operation: "DescribeAlias",
        request_member: "AliasId",
        record_member: "Alias",
    },
    minted_id: Some(("AliasId", template::GAMELIFT_ALIAS_ID_ATTRIBUTE)),
    arn: ("AliasArn", template::GAMELIFT_ALIAS_ARN_ATTRIBUTE),
    reported: &[
        ("Description", "Description"),
        ("Name", "Name"),
        ("RoutingStrategy", "RoutingStrategy"),
    ],
    kind: "alias",
};

/// The custom LOCATION: `CreateLocation` takes the `custom-…` name the declaration states and
/// nothing else but tags, and that service publishes no update of one — so the name IS the
/// resource, which is what makes it create-only
/// ([`super::super::template::name_is_create_only`]).
const LOCATION_CALLS: Calls = Calls {
    create: "CreateLocation",
    created_member: "Location",
    // The name travels as the IDENTIFIER member rather than as a copied property, which is what
    // every arm of a type the declaration NAMES does here: the physical id IS that name.
    create_members: &[],
    mapped_properties: &["LocationName", TAGS_PROPERTY],
    takes_tags: true,
    update: None,
    update_members: &[],
    delete: "DeleteLocation",
    identifier_member: "LocationName",
    read: Read::InListing {
        operation: "ListLocations",
        // "Use this parameter to narrow down results to only Amazon Web Services-managed
        // locations … or only your custom locations": a location a stack created is a custom
        // one, so the listing is narrowed to those.
        request: &[("Filters", "CUSTOM")],
        record_member: "Locations",
        match_member: "LocationName",
    },
    minted_id: None,
    arn: ("LocationArn", template::GAMELIFT_LOCATION_ARN_ATTRIBUTE),
    reported: &[("LocationName", "LocationName")],
    kind: "location",
};

/// The FLEET: every property of the type is a member of `CreateFleet` under the same name but
/// the IAM role, which that model spells `InstanceRoleArn` where the type publishes
/// `InstanceRoleARN`. `UpdateFleetAttributes` takes the `FleetId` that service minted with a
/// new name, description, protection policy, creation-limit policy, metric groups and Anywhere
/// configuration; every other property is fixed when the fleet is made
/// ([`super::super::template::replacement_properties`]).
const FLEET_CALLS: Calls = Calls {
    create: "CreateFleet",
    created_member: "FleetAttributes",
    create_members: &[
        ("AnywhereConfiguration", "AnywhereConfiguration"),
        ("BuildId", "BuildId"),
        ("CertificateConfiguration", "CertificateConfiguration"),
        ("ComputeType", "ComputeType"),
        ("Description", "Description"),
        ("EC2InboundPermissions", "EC2InboundPermissions"),
        ("EC2InstanceType", "EC2InstanceType"),
        ("FleetType", "FleetType"),
        ("InstanceRoleARN", "InstanceRoleArn"),
        (
            "InstanceRoleCredentialsProvider",
            "InstanceRoleCredentialsProvider",
        ),
        ("Locations", "Locations"),
        ("LogPaths", "LogPaths"),
        ("MetricGroups", "MetricGroups"),
        ("Name", "Name"),
        (
            "NewGameSessionProtectionPolicy",
            "NewGameSessionProtectionPolicy",
        ),
        ("PeerVpcAwsAccountId", "PeerVpcAwsAccountId"),
        ("PeerVpcId", "PeerVpcId"),
        ("ResourceCreationLimitPolicy", "ResourceCreationLimitPolicy"),
        ("RuntimeConfiguration", "RuntimeConfiguration"),
        ("ScriptId", "ScriptId"),
        ("ServerLaunchParameters", "ServerLaunchParameters"),
        ("ServerLaunchPath", "ServerLaunchPath"),
    ],
    mapped_properties: &[
        "AnywhereConfiguration",
        "BuildId",
        "CertificateConfiguration",
        "ComputeType",
        "Description",
        "EC2InboundPermissions",
        "EC2InstanceType",
        "FleetType",
        "InstanceRoleARN",
        "InstanceRoleCredentialsProvider",
        "Locations",
        "LogPaths",
        "MetricGroups",
        "Name",
        "NewGameSessionProtectionPolicy",
        "PeerVpcAwsAccountId",
        "PeerVpcId",
        "ResourceCreationLimitPolicy",
        "RuntimeConfiguration",
        "ScriptId",
        "ServerLaunchParameters",
        "ServerLaunchPath",
    ],
    takes_tags: false,
    update: Some("UpdateFleetAttributes"),
    update_members: &[
        ("AnywhereConfiguration", "AnywhereConfiguration"),
        ("Description", "Description"),
        ("MetricGroups", "MetricGroups"),
        ("Name", "Name"),
        (
            "NewGameSessionProtectionPolicy",
            "NewGameSessionProtectionPolicy",
        ),
        ("ResourceCreationLimitPolicy", "ResourceCreationLimitPolicy"),
    ],
    delete: "DeleteFleet",
    identifier_member: "FleetId",
    read: Read::InNamedList {
        operation: "DescribeFleetAttributes",
        request_member: "FleetIds",
        record_member: "FleetAttributes",
        match_member: "FleetId",
    },
    minted_id: Some(("FleetId", template::GAMELIFT_FLEET_ID_ATTRIBUTE)),
    arn: ("FleetArn", template::GAMELIFT_FLEET_ARN_ATTRIBUTE),
    reported: &[("Description", "Description"), ("Name", "Name")],
    kind: "fleet",
};

/// The game session QUEUE: every property is a member of `CreateGameSessionQueue` under the
/// same name, and `UpdateGameSessionQueue` takes every one of them beside the `Name` it
/// addresses the queue by — so only the name replaces it
/// ([`super::super::template::name_is_create_only`]).
const GAME_SESSION_QUEUE_CALLS: Calls = Calls {
    create: "CreateGameSessionQueue",
    created_member: "GameSessionQueue",
    create_members: GAME_SESSION_QUEUE_MEMBERS,
    mapped_properties: &[
        "CustomEventData",
        "Destinations",
        "FilterConfiguration",
        "LogConfiguration",
        "Name",
        "NotificationTarget",
        "PlayerLatencyPolicies",
        "PriorityConfiguration",
        TAGS_PROPERTY,
        "TimeoutInSeconds",
    ],
    takes_tags: true,
    update: Some("UpdateGameSessionQueue"),
    update_members: GAME_SESSION_QUEUE_MEMBERS,
    delete: "DeleteGameSessionQueue",
    identifier_member: "Name",
    read: Read::InNamedList {
        operation: "DescribeGameSessionQueues",
        request_member: "Names",
        record_member: "GameSessionQueues",
        match_member: "Name",
    },
    minted_id: None,
    arn: ("GameSessionQueueArn", template::GAMELIFT_ARN_ATTRIBUTE),
    reported: &[
        ("CustomEventData", "CustomEventData"),
        ("Name", "Name"),
        ("NotificationTarget", "NotificationTarget"),
        ("TimeoutInSeconds", "TimeoutInSeconds"),
    ],
    kind: "game session queue",
};

/// The members a queue's create and its update BOTH take, which is every property of the type
/// but its tag set and its NAME: the update takes that name as the handle it addresses one by
/// and the rest as the new configuration, so one list serves both.
const GAME_SESSION_QUEUE_MEMBERS: &[(&str, &str)] = &[
    ("CustomEventData", "CustomEventData"),
    ("Destinations", "Destinations"),
    ("FilterConfiguration", "FilterConfiguration"),
    ("LogConfiguration", "LogConfiguration"),
    ("NotificationTarget", "NotificationTarget"),
    ("PlayerLatencyPolicies", "PlayerLatencyPolicies"),
    ("PriorityConfiguration", "PriorityConfiguration"),
    ("TimeoutInSeconds", "TimeoutInSeconds"),
];

/// The matchmaking RULE SET: `CreateMatchmakingRuleSet` takes the name and the rule set body,
/// and that service publishes no update of one — so a changed body asks for a different rule
/// set, which CloudFormation replaces.
const MATCHMAKING_RULE_SET_CALLS: Calls = Calls {
    create: "CreateMatchmakingRuleSet",
    created_member: "RuleSet",
    create_members: &[("RuleSetBody", "RuleSetBody")],
    mapped_properties: &["Name", "RuleSetBody", TAGS_PROPERTY],
    takes_tags: true,
    update: None,
    update_members: &[],
    delete: "DeleteMatchmakingRuleSet",
    identifier_member: "Name",
    // That service REFUSES a `DescribeMatchmakingRuleSets` that names a rule set it does not
    // hold rather than leaving it out of the page, so the read asks for every rule set it holds
    // and finds this one in the listing: a resource that is gone is absent from it, which is
    // what a finished teardown looks like, and no refusal has to be told apart from a malformed
    // request. A reported rule set carries its own name as `RuleSetName`, which is the `Name`
    // the create took.
    read: Read::InListing {
        operation: "DescribeMatchmakingRuleSets",
        request: &[],
        record_member: "RuleSets",
        match_member: "RuleSetName",
    },
    minted_id: None,
    arn: ("RuleSetArn", template::GAMELIFT_ARN_ATTRIBUTE),
    reported: &[("RuleSetBody", "RuleSetBody")],
    kind: "matchmaking rule set",
};

/// The matchmaking CONFIGURATION: every property is a member of
/// `CreateMatchmakingConfiguration` under the same name, and `UpdateMatchmakingConfiguration`
/// takes every one of them beside the `Name` it addresses the configuration by.
const MATCHMAKING_CONFIGURATION_CALLS: Calls = Calls {
    create: "CreateMatchmakingConfiguration",
    created_member: "Configuration",
    create_members: MATCHMAKING_CONFIGURATION_MEMBERS,
    mapped_properties: &[
        "AcceptanceRequired",
        "AcceptanceTimeoutSeconds",
        "AdditionalPlayerCount",
        "BackfillMode",
        "CustomEventData",
        "Description",
        "FlexMatchMode",
        "GameProperties",
        "GameSessionData",
        "GameSessionQueueArns",
        "Name",
        "NotificationTarget",
        "RequestTimeoutSeconds",
        "RuleSetName",
        TAGS_PROPERTY,
    ],
    takes_tags: true,
    update: Some("UpdateMatchmakingConfiguration"),
    update_members: MATCHMAKING_CONFIGURATION_MEMBERS,
    delete: "DeleteMatchmakingConfiguration",
    identifier_member: "Name",
    // That service refuses a `DescribeMatchmakingConfigurations` naming a configuration it does
    // not hold, exactly as it does for a rule set, so this read is a listing too.
    read: Read::InListing {
        operation: "DescribeMatchmakingConfigurations",
        request: &[],
        record_member: "Configurations",
        match_member: "Name",
    },
    minted_id: None,
    arn: ("ConfigurationArn", template::GAMELIFT_ARN_ATTRIBUTE),
    reported: &[
        ("AcceptanceRequired", "AcceptanceRequired"),
        ("Description", "Description"),
        ("FlexMatchMode", "FlexMatchMode"),
        ("Name", "Name"),
        ("RequestTimeoutSeconds", "RequestTimeoutSeconds"),
        ("RuleSetName", "RuleSetName"),
    ],
    kind: "matchmaking configuration",
};

/// The members a matchmaking configuration's create and its update BOTH take, which is every
/// property of the type but its tag set and its NAME, read exactly as a queue's are.
const MATCHMAKING_CONFIGURATION_MEMBERS: &[(&str, &str)] = &[
    ("AcceptanceRequired", "AcceptanceRequired"),
    ("AcceptanceTimeoutSeconds", "AcceptanceTimeoutSeconds"),
    ("AdditionalPlayerCount", "AdditionalPlayerCount"),
    ("BackfillMode", "BackfillMode"),
    ("CustomEventData", "CustomEventData"),
    ("Description", "Description"),
    ("FlexMatchMode", "FlexMatchMode"),
    ("GameProperties", "GameProperties"),
    ("GameSessionData", "GameSessionData"),
    ("GameSessionQueueArns", "GameSessionQueueArns"),
    ("NotificationTarget", "NotificationTarget"),
    ("RequestTimeoutSeconds", "RequestTimeoutSeconds"),
    ("RuleSetName", "RuleSetName"),
];

impl Resource {
    /// The calls, members and identity of this one type.
    fn calls(self) -> &'static Calls {
        match self {
            Self::Alias => &ALIAS_CALLS,
            Self::Location => &LOCATION_CALLS,
            Self::Fleet => &FLEET_CALLS,
            Self::GameSessionQueue => &GAME_SESSION_QUEUE_CALLS,
            Self::MatchmakingRuleSet => &MATCHMAKING_RULE_SET_CALLS,
            Self::MatchmakingConfiguration => &MATCHMAKING_CONFIGURATION_CALLS,
        }
    }
}

/// Create the resource one of these declarations asks for, in Amazon GameLift Servers — so a
/// client that deployed the stack finds it in that service's own read under the identity the
/// stack published, rather than holding an identifier nothing created.
///
/// The declaration IS the request, with the tag set CloudFormation gives the resource beside
/// the declaration's own sent as the `Tags` list each create takes. The resource is recorded in
/// the service that OWNS it, so everything the declaration states is resolved there exactly as
/// it is for a client's own call: a routing strategy naming no fleet, a location name outside
/// the `custom-` form, an Anywhere fleet with no locations and a queue name another queue
/// already holds are that service's refusals, which fail the resource and roll the stack back
/// rather than publishing an identifier for a resource nothing holds.
pub(super) async fn create_gamelift_estate_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let calls = resource_kind.calls();
    refuse_unmapped_properties(resource, calls.mapped_properties)?;
    let properties = resource
        .properties
        .as_object()
        .cloned()
        .unwrap_or_else(Map::new);
    let mut request = Map::new();
    // For a type the declaration NAMES, the name is the resource's physical id and travels as
    // the member every call of that service addresses one by — so one reading of the name
    // serves the create, the update, the read and the delete. A type whose identity that
    // service mints takes no identifier on its create at all.
    if calls.minted_id.is_none() {
        request.insert(
            calls.identifier_member.to_string(),
            Value::String(resource.physical_resource_id.clone()),
        );
    }
    copy_members(&properties, calls.create_members, &mut request);
    if calls.takes_tags {
        let tags = tags_of(&resource.properties, propagated);
        if !tags.is_empty() {
            // `TagList` is modelled `len 0..200`, so an untagged resource carries no list at
            // all rather than an empty one.
            request.insert(TAGS_MEMBER.to_string(), tags_as_list(&tags, UPPER_CASED_TAG));
        }
    }
    let answered = call_gamelift(ctx, region, calls.create, &Value::Object(request)).await?;
    let created = answered
        .get(calls.created_member)
        .cloned()
        .unwrap_or(Value::Null);
    created_resource(calls, &created)
}

/// Apply a changed declaration to the resource the stack created, through the `Update…` that
/// service publishes for the type — which takes the handle it addresses the resource by with
/// the members the declaration now states.
///
/// `Ok(None)` is a type that service publishes NO update for (a custom location, a matchmaking
/// rule set): nothing is asked of it, and the deployment reports the change as not applied
/// rather than as a success that dropped it.
pub(super) async fn update_gamelift_estate_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Option<Created>, Refusal> {
    let calls = resource_kind.calls();
    let Some(operation) = calls.update else {
        return Ok(None);
    };
    let mut request = Map::new();
    request.insert(
        calls.identifier_member.to_string(),
        Value::String(resource.physical_resource_id.clone()),
    );
    if let Some(properties) = declared.as_object() {
        copy_members(properties, calls.update_members, &mut request);
    }
    let answered = call_gamelift(ctx, region, operation, &Value::Object(request)).await?;
    let updated = answered
        .get(calls.created_member)
        .cloned()
        .unwrap_or(Value::Null);
    Ok(Some(Created::attributes(reported_attributes(
        calls, &updated,
    ))))
}

/// Delete the resource a stack created, by the handle it was created under — the id Amazon
/// GameLift Servers minted for it, or the name the declaration gave it. A resource that service
/// no longer holds (judged on the error CODE and never on a message, which carries the
/// request's own values) is already in the state the delete asks for.
pub(super) async fn delete_gamelift_estate_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    let calls = resource_kind.calls();
    let mut request = Map::new();
    request.insert(
        calls.identifier_member.to_string(),
        Value::String(physical_resource_id.to_string()),
    );
    match call_gamelift(ctx, region, calls.delete, &Value::Object(request)).await {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == GAMELIFT_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The resource's configuration as Amazon GameLift Servers reports it, for drift detection and
/// for the PRE-CREATE name check a deployment puts to the owning service: that service's own
/// read of the handle the stack published, under the properties the type declares those members
/// as. A resource it no longer holds was deleted, which is what `None` reports.
pub(super) async fn describe_gamelift_estate_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let calls = resource_kind.calls();
    Ok(reported_record(ctx, region, calls, physical_resource_id)
        .await?
        .map(|record| reported_as_properties(&record, calls.reported)))
}

/// What a create answered, as the resource's identity.
///
/// For a type whose identity that service MINTS, the id it answered is the physical id — the
/// value the type's `Ref` returns and the handle every later call takes — and a record carrying
/// no id at all is a FAILED create rather than a created resource, since there would be no
/// handle a client could call that service with. For a type the declaration NAMES, the physical
/// id is already that name, so only the attributes the record carries are reported.
fn created_resource(calls: &Calls, created: &Value) -> Result<Created, Refusal> {
    let attributes = reported_attributes(calls, created);
    let Some((id_member, _)) = calls.minted_id else {
        return Ok(Created::attributes(attributes));
    };
    let id = reported_text(created, id_member).unwrap_or_default();
    if id.is_empty() {
        return Err(Refusal {
            code: "InternalFailure".to_string(),
            message: format!(
                "the Amazon GameLift Servers control plane answered a created {} without a \
                 {id_member}",
                calls.kind
            ),
        });
    }
    Ok(Created {
        physical_resource_id: Some(id),
        attributes,
    })
}

/// The attributes ONE reported record gives the resource: the ARN that service names it by and,
/// for a type whose identity it mints, that identity — each read off its own report rather than
/// recomputed. A value the report does not carry contributes no attribute at all, so the
/// resource keeps what the naming rules computed rather than taking an empty one.
fn reported_attributes(calls: &Calls, reported: &Value) -> BTreeMap<String, String> {
    let mut attributes = BTreeMap::new();
    if let Some((id_member, id_attribute)) = calls.minted_id {
        if let Some(id) = reported_text(reported, id_member) {
            attributes.insert(id_attribute.to_string(), id);
        }
    }
    let (arn_member, arn_attribute) = calls.arn;
    if let Some(arn) = reported_text(reported, arn_member) {
        attributes.insert(arn_attribute.to_string(), arn);
    }
    attributes
}

/// The record Amazon GameLift Servers reports for ONE resource, by the handle it was created
/// under, or `None` where it holds none — its `NotFoundException`, or a listing the resource is
/// not in, which is what a finished teardown looks like either way.
async fn reported_record(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    calls: &Calls,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let (operation, request, record_member, match_member) = match calls.read {
        Read::One {
            operation,
            request_member,
            record_member,
        } => {
            let mut request = Map::new();
            request.insert(
                request_member.to_string(),
                Value::String(physical_resource_id.to_string()),
            );
            (operation, request, record_member, None)
        }
        Read::InNamedList {
            operation,
            request_member,
            record_member,
            match_member,
        } => {
            let mut request = Map::new();
            request.insert(
                request_member.to_string(),
                Value::Array(vec![Value::String(physical_resource_id.to_string())]),
            );
            (operation, request, record_member, Some(match_member))
        }
        Read::InListing {
            operation,
            request: narrowing,
            record_member,
            match_member,
        } => {
            let mut request = Map::new();
            for (member, value) in narrowing {
                request.insert(
                    (*member).to_string(),
                    Value::Array(vec![Value::String((*value).to_string())]),
                );
            }
            (operation, request, record_member, Some(match_member))
        }
    };
    let answered = match call_gamelift(ctx, region, operation, &Value::Object(request)).await {
        Ok(answered) => answered,
        Err(refusal) if refusal.code == GAMELIFT_NOT_FOUND => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    let Some(match_member) = match_member else {
        return Ok(answered.get(record_member).cloned());
    };
    Ok(answered
        .get(record_member)
        .and_then(Value::as_array)
        .and_then(|records| {
            records
                .iter()
                .find(|record| {
                    reported_text(record, match_member).as_deref() == Some(physical_resource_id)
                })
                .cloned()
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A type this family registers is a type a template may DECLARE: a registered type the
    /// catalogue of recognised types does not carry would be refused at submit with
    /// "Unrecognized resource types", so no stack could ever reach the arms that provision it.
    #[test]
    fn every_registered_type_is_recognized() {
        for resource_type in EVERY_GAMELIFT_ESTATE_TYPE {
            assert!(
                crate::state::resource_types::is_recognized(resource_type),
                "case {resource_type:?}: expected the catalogue of recognised types to carry \
                 it, it does not"
            );
        }
    }

    /// And it is a type something PROVISIONS: a recognised type with no provisioner would
    /// deploy as declared-only, and a client that deployed it would read nothing back from the
    /// control plane that is supposed to own it.
    #[test]
    fn every_registered_type_has_a_provisioner() {
        for resource_type in EVERY_GAMELIFT_ESTATE_TYPE {
            assert!(
                resource_of(resource_type).is_some()
                    && crate::state::provisioner::provisioner_for(resource_type).is_some(),
                "case {resource_type:?}: expected a provisioner, got none"
            );
        }
    }

    /// Every property an arm maps onto its create or its update is one the type publishes, and
    /// every attribute the arms re-point is one of the type's catalogued return values — so the
    /// request a declaration builds and the values the stack publishes cannot drift from the
    /// catalogue.
    #[test]
    fn mapped_members_and_attributes_match_the_catalogue() {
        for resource_type in EVERY_GAMELIFT_ESTATE_TYPE {
            let resource_kind =
                resource_of(resource_type).expect("every registered type has a kind");
            let calls = resource_kind.calls();
            for (property, _) in calls.create_members.iter().chain(calls.update_members) {
                assert!(
                    calls.mapped_properties.contains(property),
                    "case {resource_type:?}: expected {property:?} to be a property the type \
                     publishes, the mapped list is {:?}",
                    calls.mapped_properties
                );
            }
            let published = crate::state::template::published_attribute_names(resource_type);
            let (_, arn_attribute) = calls.arn;
            assert!(
                published.contains(&arn_attribute),
                "case {resource_type:?}: expected {arn_attribute:?} among the published return \
                 values {published:?}"
            );
            if let Some((_, id_attribute)) = calls.minted_id {
                assert!(
                    published.contains(&id_attribute),
                    "case {resource_type:?}: expected {id_attribute:?} among the published \
                     return values {published:?}"
                );
            }
        }
    }
}
