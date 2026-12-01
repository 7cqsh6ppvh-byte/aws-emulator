// SPDX-License-Identifier: CC0-1.0

//! The AMAZON LOCATION SERVICE resources a stack declares: the geofence collection, the map,
//! the place index, the route calculator, the tracker and the API key, each created in
//! Location itself through that service's own `Create…` and removed by its own `Delete…`,
//! plus the tracker-to-geofence-collection ASSOCIATION its `AssociateTrackerConsumer` makes.
//!
//! One file of [`super`]'s per-type arms, dispatched to by its `Provisioner`, because every
//! one of these types is one call of ONE service and they share everything about how that
//! call is made: the signing name, the `restJson1` wire, the shape of the request (the name
//! CloudFormation decided, the members the declaration states, the tag map the create takes)
//! and the answer to read the resource's ARN off. What differs per type is a row of
//! [`LOCATION_PLANES`] rather than a function.
//!
//! ## The rule these arms implement
//!
//! Each of these resources has a CLIENT-SUPPLIED name — `CollectionName`, `MapName`,
//! `IndexName`, `CalculatorName`, `TrackerName`, `KeyName`, every one `@required` and every
//! one the handle each later call of that service takes — and the resource's physical id IS
//! that name, so `{"Ref": "<logical id>"}` resolves to exactly the name the template
//! declared and Location's own read finds the resource under it. The name is therefore NOT
//! something CloudFormation mints for such a resource: it generates one only where the
//! template states none ([`super::template::naming_rules`]), and the type's name property is
//! registered so the declared name is the one in force
//! ([`super::template::declared_name_property`]).
//!
//! What the create ANSWERS is the ARN that service built for the resource and the instant it
//! recorded it at, neither of which the template states, so both reach the resource off that
//! answer ([`created_location_resource`]) — and a refusal of the create is Location's own,
//! which fails the resource and rolls the stack back rather than publishing a name for a
//! resource that service never accepted: an unsupported `DataSource`, a `KmsKeyId` naming no
//! key, a name already taken.
//!
//! A TRACKER CONSUMER is the one type here that declares no resource of its own: it is the
//! association between a tracker and a geofence collection, which that service's own
//! `AssociateTrackerConsumer` makes and `DisassociateTrackerConsumer` removes, and what
//! identifies one is the pair it binds ([`super::template::composite_identity_properties`]).

use super::*;

/// Amazon Location Service's signing name, from its own model (`sigv4Name: geo`, which is
/// also its `awsService.arnNamespace`). It speaks `restJson1`, so its calls ride on
/// [`call_rest_json_named`], each on the URI its own operation's `@http` binding declares,
/// naming the operation so a refusal is reported the way that service's own SDK raises it.
///
/// Read by the SDK-diagnostic catalogue too ([`super::provisioning`]), which names the service
/// that signing name belongs to, so the two cannot disagree about which service these calls
/// reach.
pub(in crate::state) const LOCATION_SIGNING_NAME: &str = "geo";

/// The error code Amazon Location answers for a resource it does not hold — the modelled 404
/// of every one of its reads and deletes — judged on the CODE and never on a message carrying
/// the request's own values.
pub(super) const LOCATION_RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The properties an `AWS::Location::TrackerConsumer` declares, which are the two values its
/// association is addressed by: the tracker the positions are evaluated for and the geofence
/// collection evaluating them (`AssociateTrackerConsumer`'s own `TrackerName` and
/// `ConsumerArn`).
const TRACKER_NAME_PROPERTY: &str = "TrackerName";
const CONSUMER_ARN_PROPERTY: &str = "ConsumerArn";

/// The member every Amazon Location create takes a resource's TAGS as: the `TagMap` of key to
/// value its own `Tags` member is, on every one of these creates.
const LOCATION_TAGS_MEMBER: &str = "Tags";

/// The attribute names a resource of these types publishes its two instants under, and the
/// members Location's own answers carry them in: a create answers the instant it recorded the
/// resource at, and a read answers that beside the instant of the last change to it.
const CREATE_TIME_ATTRIBUTE: &str = "CreateTime";
const UPDATE_TIME_ATTRIBUTE: &str = "UpdateTime";

/// Which Amazon Location resource plane a declaration belongs to: one variant per type
/// [`LOCATION_PLANES`] carries a row for, so the catalogue resolves the type once and the
/// arms take the row rather than the type name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::state) enum Resource {
    GeofenceCollection,
    Map,
    PlaceIndex,
    RouteCalculator,
    Tracker,
    ApiKey,
}

/// One Amazon Location resource plane: the calls that create, read and remove a resource of
/// the type, the members its create takes, and what its answer carries.
pub(super) struct Plane {
    /// The CloudFormation type this row is for.
    pub(super) resource_type: &'static str,
    /// The URI the plane's resources are bound under: the create is a `POST` to it, and a
    /// read and a delete address one resource at `<path>/{name}` — the three bindings every
    /// one of these planes declares (`smithy_query(operation="CreateMap,DescribeMap,
    /// DeleteMap")` and its siblings).
    pub(super) path: &'static str,
    /// The three operations, as Location's own model names them, so a refusal is reported
    /// the way that service's SDK raises it.
    pub(super) create: &'static str,
    pub(super) read: &'static str,
    pub(super) delete: &'static str,
    /// The member that NAMES the resource, on the create's request and on every answer: the
    /// property a declaration states it under as well, the type's property and the API's
    /// member being spelled identically.
    pub(super) name_member: &'static str,
    /// The member the create answers the ARN that service built in.
    pub(super) arn_member: &'static str,
    /// The properties beside the name and the tags that are members of the create, as
    /// (property, member) — spelled identically on both sides, this service's own API being
    /// what the type's properties are published from.
    pub(super) members: &'static [(&'static str, &'static str)],
    /// Every property the type publishes, which is what a declaration may state: a property
    /// no arm here maps onto the create's request is refused rather than dropped silently
    /// ([`refuse_unmapped_properties`]).
    pub(super) properties: &'static [&'static str],
}

/// One plane per Amazon Location resource type, each reached from its own variant
/// ([`plane_of`]) so the compiler proves every variant has one and no declaration can be
/// provisioned through another type's calls.
///
/// Sources: each type's own "Properties" and "Return values" sections in the CloudFormation
/// resource reference, against the create's input members in Location's own model
/// (`smithy_query(operation="CreateGeofenceCollection,CreateMap,CreatePlaceIndex,
/// CreateRouteCalculator,CreateTracker,CreateKey")`), which that service spells identically —
/// so nothing is re-cased here.
///
/// The geofence collection, whose `KmsKeyId` names the customer managed key the collection is
/// encrypted under: a key Location does not resolve is ITS refusal, which fails the resource.
const GEOFENCE_COLLECTION_PLANE: Plane = Plane {
        resource_type: LOCATION_GEOFENCE_COLLECTION,
        path: "/geofencing/v0/collections",
        create: "CreateGeofenceCollection",
        read: "DescribeGeofenceCollection",
        delete: "DeleteGeofenceCollection",
        name_member: "CollectionName",
        arn_member: "CollectionArn",
        members: &[
            ("Description", "Description"),
            ("KmsKeyId", "KmsKeyId"),
            ("PricingPlan", "PricingPlan"),
            ("PricingPlanDataSource", "PricingPlanDataSource"),
        ],
        properties: &[
            "CollectionName",
            "Description",
            "KmsKeyId",
            "PricingPlan",
            "PricingPlanDataSource",
            LOCATION_TAGS_MEMBER,
        ],
};

/// The map, whose `Configuration` is the `MapConfiguration` structure `CreateMap` takes: the
/// style it renders, which that service resolves against its own catalogue.
const MAP_PLANE: Plane = Plane {
        resource_type: LOCATION_MAP,
        path: "/maps/v0/maps",
        create: "CreateMap",
        read: "DescribeMap",
        delete: "DeleteMap",
        name_member: "MapName",
        arn_member: "MapArn",
        members: &[
            ("Configuration", "Configuration"),
            ("Description", "Description"),
            ("PricingPlan", "PricingPlan"),
        ],
        properties: &[
            "MapName",
            "Configuration",
            "Description",
            "PricingPlan",
            LOCATION_TAGS_MEMBER,
        ],
};

/// The place index, whose `DataSource` is the geospatial data provider it geocodes against: a
/// value outside the documented set is that service's own refusal.
const PLACE_INDEX_PLANE: Plane = Plane {
        resource_type: LOCATION_PLACE_INDEX,
        path: "/places/v0/indexes",
        create: "CreatePlaceIndex",
        read: "DescribePlaceIndex",
        delete: "DeletePlaceIndex",
        name_member: "IndexName",
        arn_member: "IndexArn",
        members: &[
            ("DataSource", "DataSource"),
            ("DataSourceConfiguration", "DataSourceConfiguration"),
            ("Description", "Description"),
            ("PricingPlan", "PricingPlan"),
        ],
        properties: &[
            "IndexName",
            "DataSource",
            "DataSourceConfiguration",
            "Description",
            "PricingPlan",
            LOCATION_TAGS_MEMBER,
        ],
};

/// The route calculator, whose `DataSource` is the traffic and road network provider it routes
/// with — the same kind of refusal as the index's.
const ROUTE_CALCULATOR_PLANE: Plane = Plane {
        resource_type: LOCATION_ROUTE_CALCULATOR,
        path: "/routes/v0/calculators",
        create: "CreateRouteCalculator",
        read: "DescribeRouteCalculator",
        delete: "DeleteRouteCalculator",
        name_member: "CalculatorName",
        arn_member: "CalculatorArn",
        members: &[
            ("DataSource", "DataSource"),
            ("Description", "Description"),
            ("PricingPlan", "PricingPlan"),
        ],
        properties: &[
            "CalculatorName",
            "DataSource",
            "Description",
            "PricingPlan",
            LOCATION_TAGS_MEMBER,
        ],
};

/// The tracker, which positions are written to and whose consumers evaluate them.
const TRACKER_PLANE: Plane = Plane {
        resource_type: LOCATION_TRACKER,
        path: "/tracking/v0/trackers",
        create: "CreateTracker",
        read: "DescribeTracker",
        delete: "DeleteTracker",
        name_member: TRACKER_NAME_PROPERTY,
        arn_member: "TrackerArn",
        members: &[
            ("Description", "Description"),
            ("EventBridgeEnabled", "EventBridgeEnabled"),
            (
                "KmsKeyEnableGeospatialQueries",
                "KmsKeyEnableGeospatialQueries",
            ),
            ("KmsKeyId", "KmsKeyId"),
            ("PositionFiltering", "PositionFiltering"),
            ("PricingPlan", "PricingPlan"),
            ("PricingPlanDataSource", "PricingPlanDataSource"),
        ],
        properties: &[
            TRACKER_NAME_PROPERTY,
            "Description",
            "EventBridgeEnabled",
            "KmsKeyEnableGeospatialQueries",
            "KmsKeyId",
            "PositionFiltering",
            "PricingPlan",
            "PricingPlanDataSource",
            LOCATION_TAGS_MEMBER,
        ],
};

/// The API key, whose `Restrictions` scope what its bearer may call and on which resources,
/// and whose expiry the declaration states one way or the other (`ExpireTime`, `NoExpiry`).
///
/// `ForceUpdate` is in the published property list but is NOT a member of the create: it is
/// the flag `UpdateKey` takes to apply a restriction change to a key already in use, so it
/// says nothing about the key being created and there is nothing for a create to apply it to.
const API_KEY_PLANE: Plane = Plane {
        resource_type: LOCATION_API_KEY,
        path: "/metadata/v0/keys",
        create: "CreateKey",
        read: "DescribeKey",
        delete: "DeleteKey",
        name_member: "KeyName",
        arn_member: "KeyArn",
        members: &[
            ("Restrictions", "Restrictions"),
            ("Description", "Description"),
            ("ExpireTime", "ExpireTime"),
            ("NoExpiry", "NoExpiry"),
        ],
        properties: &[
            "KeyName",
            "Restrictions",
            "Description",
            "ExpireTime",
            "ForceUpdate",
            "NoExpiry",
            LOCATION_TAGS_MEMBER,
        ],
};

/// The plane a declaration of `resource` belongs to: one arm per variant, so every variant
/// has a plane and nothing falls back onto another type's calls.
pub(super) fn plane_of(resource: Resource) -> &'static Plane {
    match resource {
        Resource::GeofenceCollection => &GEOFENCE_COLLECTION_PLANE,
        Resource::Map => &MAP_PLANE,
        Resource::PlaceIndex => &PLACE_INDEX_PLANE,
        Resource::RouteCalculator => &ROUTE_CALCULATOR_PLANE,
        Resource::Tracker => &TRACKER_PLANE,
        Resource::ApiKey => &API_KEY_PLANE,
    }
}

/// Which plane a resource TYPE belongs to, or `None` for a type of another service.
pub(super) fn resource_of(resource_type: &str) -> Option<Resource> {
    match resource_type {
        LOCATION_GEOFENCE_COLLECTION => Some(Resource::GeofenceCollection),
        LOCATION_MAP => Some(Resource::Map),
        LOCATION_PLACE_INDEX => Some(Resource::PlaceIndex),
        LOCATION_ROUTE_CALCULATOR => Some(Resource::RouteCalculator),
        LOCATION_TRACKER => Some(Resource::Tracker),
        LOCATION_API_KEY => Some(Resource::ApiKey),
        _ => None,
    }
}

/// Create the resource one of these declarations asks for in Amazon Location itself, so a
/// client that deployed the stack reaches it through that service's own API — `DescribeMap`,
/// `DescribePlaceIndex`, `DescribeRouteCalculator`, `DescribeKey` — under the identifier the
/// stack published, rather than reading nothing back for it.
///
/// The resource is created under the name CloudFormation decided ([`declared_name`] — the
/// name the declaration states, or the `<stack>-<logical id>-<unique id>` name it generated
/// for a declaration that states none), carrying the members the declaration states under the
/// names the create takes them as, plus the tags the declaration asks for beside the ones
/// CloudFormation gives the resource ([`tags_of`]) as the tag MAP every one of these creates
/// takes.
///
/// Location's own validation is what judges those values: a `DataSource` outside the
/// documented providers, a `KmsKeyId` that service cannot resolve to a key, a style no map
/// configuration publishes or a name already in use each leave the resource `CREATE_FAILED`
/// and roll the stack back, rather than a stack reporting a resource that service never
/// accepted.
///
/// What comes back is the ARN that service built for the resource and the instant it recorded
/// it at, which no naming rule could compute: both are reported as this resource's attributes
/// ([`created_location_resource`]). The physical id is NOT replaced — it is the name the
/// resource was created under, which is what the type's `Ref` returns.
pub(super) async fn create_location_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: Resource,
    declared: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let plane = plane_of(resource);
    refuse_unmapped_properties(declared, plane.properties)?;
    let mut request = Map::new();
    request.insert(
        plane.name_member.to_string(),
        Value::String(declared_name(declared)),
    );
    if let Some(properties) = declared.properties.as_object() {
        copy_members(properties, plane.members, &mut request);
    }
    let tags = tags_as_map(&tags_of(&declared.properties, propagated));
    if !tags.is_empty() {
        request.insert(LOCATION_TAGS_MEMBER.to_string(), Value::Object(tags));
    }
    let answered = call_location(
        ctx,
        region,
        plane.create,
        "POST",
        plane.path,
        Some(&Value::Object(request)),
    )
    .await?;
    created_location_resource(plane, &answered)
}

/// What a create answered, as this resource's attributes: the ARN Amazon Location built for
/// it under every name a type publishes an ARN under ([`template::arn_attributes`]) and under
/// the one the type's own "Return values" section names it by (`CollectionArn`, `MapArn`,
/// `IndexArn`, `CalculatorArn`, `TrackerArn`, `KeyArn` — the member that create's own answer
/// carries it in), plus the instant that service recorded the resource at.
///
/// Both ARN spellings, because the uniform convention reads a type's ARN off its LAST SEGMENT
/// (`GeofenceCollectionArn`) while these types publish it under the resource's own noun
/// (`CollectionArn`): one resource has one ARN whatever the name reading it is spelled like,
/// so every one of those names answers the ARN that service built — which is what keeps
/// `Fn::GetAtt` over a published ARN from resolving to nothing.
///
/// The instant is published in the form these types' own return values document — "the
/// timestamp for when the resource was created in ISO 8601 format:
/// `YYYY-MM-DDThh:mm:ss.sssZ`", for `CreateTime` and `UpdateTime` alike — rather than as the
/// text came ([`published_instant_text`]): the attribute is CloudFormation's to report, and a
/// client comparing it against its own rendering of the instant that service answers reads one
/// form whatever that instant's milliseconds happen to be.
///
/// `UpdateTime` is that same instant: the create answers only the instant it recorded, and
/// that service's own read reports the instant of the LAST change to a resource — which, for
/// one that has just been created and not changed since, is its creation instant.
///
/// An answer carrying no ARN is reported as a failure rather than recorded as a resource
/// whose published ARN this module invented.
fn created_location_resource(plane: &Plane, answered: &Value) -> Result<Created, Refusal> {
    let Some(arn) = reported_text(answered, plane.arn_member) else {
        return Err(Refusal {
            code: UNIDENTIFIED_FAILURE.to_string(),
            message: format!("{} answered no {}", plane.create, plane.arn_member),
        });
    };
    let mut attributes: BTreeMap<String, String> =
        template::arn_attributes(plane.resource_type, &arn)
            .into_iter()
            .collect();
    attributes.insert(plane.arn_member.to_string(), arn);
    if let Some(created) = reported_text(answered, CREATE_TIME_ATTRIBUTE)
        .as_deref()
        .and_then(published_instant_text)
    {
        attributes.insert(UPDATE_TIME_ATTRIBUTE.to_string(), created.clone());
        attributes.insert(CREATE_TIME_ATTRIBUTE.to_string(), created);
    }
    Ok(Created {
        physical_resource_id: None,
        attributes,
    })
}

/// The instant `reported` names, in the ISO 8601 `YYYY-MM-DDThh:mm:ss.sssZ` form these types'
/// published return values document — and `None` for text that is no instant at all, which
/// leaves the attribute off rather than publishing text nothing read.
///
/// Both halves are the tree's own: the reading of a date-time string, which admits the UTC
/// offset RFC 3339 also allows, and the millisecond rendering of the instant it names
/// ([`::service_common::date_time_json`]).
fn published_instant_text(reported: &str) -> Option<String> {
    let instant = ::service_common::date_time_json::date_time_of(reported)?;
    ::service_common::date_time_json::date_time_text_with(
        &instant,
        ::service_common::date_time_json::FractionalSeconds::Milliseconds,
    )
}

/// Delete the resource a stack created, addressed by the name it was created under — this
/// resource's physical id, which is the one handle every one of these deletes takes.
///
/// A resource Location no longer holds (its modelled 404) is already in the state the delete
/// asks for.
pub(super) async fn delete_location_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: Resource,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    let plane = plane_of(resource);
    match call_location(
        ctx,
        region,
        plane.delete,
        "DELETE",
        &format!("{}/{}", plane.path, percent_encoded(physical_resource_id)),
        None,
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == LOCATION_RESOURCE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The resource's configuration as Amazon Location reports it, for drift detection, under the
/// property names the type declares — so a declared member is compared against the member of
/// the same name that service answers with.
///
/// A resource that read no longer holds was deleted, which for a READ is what
/// [`Provisioner::actual_configuration`] reports as `DELETED`.
///
/// `Tags` are not reported: the types publish them as a `[{Key, Value}]` list where this
/// service answers a tag MAP, and a property the actual document does not carry is not
/// evidence of anything ([`super::drift`]) — so a resource's tags are never read as drift
/// rather than compared against a set spelled another way.
pub(super) async fn describe_location_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: Resource,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let plane = plane_of(resource);
    let answered = match call_location(
        ctx,
        region,
        plane.read,
        "GET",
        &format!("{}/{}", plane.path, percent_encoded(physical_resource_id)),
        None,
    )
    .await
    {
        Ok(answered) => answered,
        Err(refusal) if refusal.code == LOCATION_RESOURCE_NOT_FOUND => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    let mut members = vec![(plane.name_member, plane.name_member)];
    members.extend_from_slice(plane.members);
    Ok(Some(reported_as_properties(&answered, &members)))
}

/// Associate the geofence collection an `AWS::Location::TrackerConsumer` names with the
/// tracker it names, through that service's own `AssociateTrackerConsumer` — so the
/// positions written to the tracker are evaluated against that collection's geofences, which
/// is what the declaration asked for.
///
/// The association declares nothing of its own: its identity is the pair it binds
/// ([`super::template::composite_identity_properties`]), which CloudFormation composes from
/// the declaration, so nothing of the answer replaces it. A tracker or a collection Location
/// does not hold is ITS refusal (a modelled 404), which fails the resource.
pub(super) async fn associate_tracker_consumer(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    declared: &StoredResource,
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(declared, LOCATION_TRACKER_CONSUMER_IDENTITY)?;
    let (tracker_name, consumer_arn) = tracker_consumer_of(declared)?;
    let mut request = Map::new();
    request.insert(
        CONSUMER_ARN_PROPERTY.to_string(),
        Value::String(consumer_arn),
    );
    call_location(
        ctx,
        region,
        ASSOCIATE_TRACKER_CONSUMER,
        "POST",
        &tracker_consumers_uri(&tracker_name),
        Some(&Value::Object(request)),
    )
    .await?;
    Ok(Created::default())
}

/// Remove the association a stack made, through that service's own
/// `DisassociateTrackerConsumer`, addressed by the pair it binds — which is this resource's
/// physical id. An association Location no longer holds (its modelled 404) is already in the
/// state the delete asks for.
pub(super) async fn disassociate_tracker_consumer(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    declared: &StoredResource,
) -> Result<(), Refusal> {
    let (tracker_name, consumer_arn) = tracker_consumer_of(declared)?;
    match call_location(
        ctx,
        region,
        DISASSOCIATE_TRACKER_CONSUMER,
        "DELETE",
        &format!(
            "{}/{}",
            tracker_consumers_uri(&tracker_name),
            percent_encoded(&consumer_arn)
        ),
        None,
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == LOCATION_RESOURCE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// Whether Amazon Location still holds the association a stack made, as the properties the
/// type declares — read out of the consumers that service reports for the tracker, which is
/// the only read it publishes for one.
///
/// An association the listing RAN OUT without carrying was removed, which for a READ is what
/// [`Provisioner::actual_configuration`] reports as `DELETED`. A listing that is still
/// offering pages when the bounded walk ends is a different answer — the walk did not reach
/// the end, so nothing is known — and is reported as a failure rather than as a resource
/// that is gone ([`MOST_CONSUMER_PAGES`]).
pub(super) async fn describe_tracker_consumer(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    declared: &StoredResource,
) -> Result<Option<Value>, Refusal> {
    let (tracker_name, consumer_arn) = tracker_consumer_of(declared)?;
    let mut next: Option<String> = None;
    // Bounded: a listing that kept answering a token would otherwise spin here, and a tracker
    // holds at most five consumers ("You can associate up to five geofence collections to
    // each tracker resource"), so a handful of pages is already far past it.
    for _ in 0..MOST_CONSUMER_PAGES {
        let mut request = Map::new();
        if let Some(token) = next.take() {
            request.insert(
                CONSUMER_PAGE_TOKEN_MEMBER.to_string(),
                Value::String(token),
            );
        }
        let answered = match call_location(
            ctx,
            region,
            LIST_TRACKER_CONSUMERS,
            "POST",
            &format!("{}/list-consumers", tracker_uri(&tracker_name)),
            Some(&Value::Object(request)),
        )
        .await
        {
            Ok(answered) => answered,
            // A tracker that service does not hold holds no association either.
            Err(refusal) if refusal.code == LOCATION_RESOURCE_NOT_FOUND => return Ok(None),
            Err(refusal) => return Err(refusal),
        };
        let listed = answered
            .get(CONSUMER_ARNS_MEMBER)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if listed
            .iter()
            .any(|listed| listed.as_str() == Some(consumer_arn.as_str()))
        {
            let mut held = Map::new();
            held.insert(
                TRACKER_NAME_PROPERTY.to_string(),
                Value::String(tracker_name),
            );
            held.insert(
                CONSUMER_ARN_PROPERTY.to_string(),
                Value::String(consumer_arn),
            );
            return Ok(Some(Value::Object(held)));
        }
        match reported_text(&answered, CONSUMER_PAGE_TOKEN_MEMBER) {
            Some(token) => next = Some(token),
            None => return Ok(None),
        }
    }
    // The walk ended with the listing still offering a page, so whether the tracker holds the
    // association is unknown: reported as a failure, because a resource that was not reached
    // is not a resource that is gone.
    Err(Refusal {
        code: UNIDENTIFIED_FAILURE.to_string(),
        message: format!(
            "{LIST_TRACKER_CONSUMERS} offered more than {MOST_CONSUMER_PAGES} pages of \
             consumers for one tracker"
        ),
    })
}

/// The tracker and the geofence collection an association's declaration names, read off its
/// resolved properties.
///
/// A declaration missing either is one nothing could be associated from, which is reported as
/// a refusal rather than as a call made with a value this module invented. (A declaration
/// that states neither is already refused by the type's own schema
/// ([`super::provisioning::model_validation`]) before this arm runs.)
fn tracker_consumer_of(declared: &StoredResource) -> Result<(String, String), Refusal> {
    let named = |property: &str| {
        declared
            .properties
            .get(property)
            .and_then(Value::as_str)
            .map(ToString::to_string)
    };
    let (Some(tracker_name), Some(consumer_arn)) = (
        named(TRACKER_NAME_PROPERTY),
        named(CONSUMER_ARN_PROPERTY),
    ) else {
        return Err(Refusal {
            code: UNIDENTIFIED_FAILURE.to_string(),
            message: format!(
                "{LOCATION_TRACKER_CONSUMER} names no {TRACKER_NAME_PROPERTY} and \
                 {CONSUMER_ARN_PROPERTY} to associate"
            ),
        });
    };
    Ok((tracker_name, consumer_arn))
}

/// The operations the association arms call, as Location's own model names them.
const ASSOCIATE_TRACKER_CONSUMER: &str = "AssociateTrackerConsumer";
const DISASSOCIATE_TRACKER_CONSUMER: &str = "DisassociateTrackerConsumer";
const LIST_TRACKER_CONSUMERS: &str = "ListTrackerConsumers";

/// The member `ListTrackerConsumers` reports a tracker's associated collections in, and the
/// member a page of that listing carries its continuation token in, on the request and on the
/// answer alike (its `@paginated` `inputToken`/`outputToken`).
const CONSUMER_ARNS_MEMBER: &str = "ConsumerArns";
const CONSUMER_PAGE_TOKEN_MEMBER: &str = "NextToken";

/// How many pages of that listing one existence check reads before it gives up: a tracker
/// holds at most five consumers, so this is already far past what any answer can need, and it
/// is what keeps the walk above finite. Running out is reported as a failure rather than as an
/// association that is gone.
const MOST_CONSUMER_PAGES: usize = 4;

/// The URI one tracker is addressed at, and the URI its CONSUMERS are bound under — the
/// `@http` bindings of the tracker's own operations and of the association's
/// (`/tracking/v0/trackers/{TrackerName}`, `.../consumers`).
fn tracker_uri(tracker_name: &str) -> String {
    format!("/tracking/v0/trackers/{}", percent_encoded(tracker_name))
}

/// See [`tracker_uri`].
fn tracker_consumers_uri(tracker_name: &str) -> String {
    format!("{}/consumers", tracker_uri(tracker_name))
}

/// Call one operation of Amazon Location on the `restJson1` wire its model declares: the
/// method and URI that operation's own `@http` binding declares, carrying the request
/// document where it has one.
async fn call_location(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    operation: &str,
    method: &'static str,
    uri: &str,
    request: Option<&Value>,
) -> Result<Value, Refusal> {
    call_rest_json_named(
        ctx,
        LOCATION_SIGNING_NAME,
        region,
        operation,
        method,
        uri,
        request,
    )
    .await
}
