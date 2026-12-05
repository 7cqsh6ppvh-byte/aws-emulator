// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of the Amazon SES API v2 control plane: the six resources
//! an `AWS::SES::ConfigurationSetEventDestination`, `AWS::SES::ContactList`,
//! `AWS::SES::DedicatedIpPool`, `AWS::SES::MultiRegionEndpoint`, `AWS::SES::Tenant` and
//! `AWS::SES::VdmAttributes` declare. One file of [`super`]'s per-type arms and of its
//! catalogue, dispatched to by its `Provisioner::SesV2Resource` variant, which carries which
//! of the six the declaration is ([`Resource`]).
//!
//! Each of them is created by that API's own `Create…`/`Put…` call and removed by its own
//! `Delete…`, over the in-process transport a `restJson1` service is reached on
//! ([`call_rest_json_named`], the protocol the v2 model declares, with each operation named so
//! a refusal is reported the way that service's own SDK raises it) — so a resource a stack
//! creates is the same resource a client's own call would have created, and that service's own
//! `Get…` reports it. Every property of these types IS the member of the same name on its
//! create, so there is no re-casing anywhere in this file; a declared property no arm maps
//! onto the request is REFUSED rather than dropped, so a stack never reports a resource
//! configured with less than its declaration asked for.
//!
//! None of the six identities is a value the owning service mints: a contact list, a dedicated
//! IP pool, a multi-region endpoint and a tenant are each addressed by the NAME the declaration
//! states, an event destination by its own name beside the configuration set that holds it, and
//! the VDM configuration is the account's SINGLETON — `PutAccountVdmAttributes` takes no
//! identifier at all. So the physical id the naming rules compute is the identity in force, and
//! the only values read back off the owning service are the ones it really decides: the
//! `TenantArn` a tenant's create answered and the `EndpointId` and `Status` a multi-region
//! endpoint's reads report.
//!
//! The tags CloudFormation gives a resource travel beside the declaration's own on the create
//! itself, as the `TagList` of `{Key, Value}` pairs each of those creates takes — which is what
//! makes a stack's tags visible through that service's own `ListTagsForResource` on the ARN it
//! addresses the resource by.

use super::*;

// The members of a declaration this file carries onto a call under their own names: a property
// the declaration does not state contributes nothing, so a member the type leaves out reaches
// the owning service absent rather than empty. That reading is already written once for this
// catalogue ([`super::event_buses::declared_members`]), so these arms share it rather than
// carrying a copy.
use super::event_buses::declared_members;

/// Which of the six resources a declaration is, carried by the one `Provisioner` variant these
/// arms are reached through so the six share one set of arms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Resource {
    /// `AWS::SES::ConfigurationSetEventDestination`.
    EventDestination,
    /// `AWS::SES::ContactList`.
    ContactList,
    /// `AWS::SES::DedicatedIpPool`.
    DedicatedIpPool,
    /// `AWS::SES::MultiRegionEndpoint`.
    MultiRegionEndpoint,
    /// `AWS::SES::Tenant`.
    Tenant,
    /// `AWS::SES::VdmAttributes`.
    VdmAttributes,
}

/// The resource-type names of the six, as AWS's own CloudFormation resource and property type
/// reference publishes them: the `SES` namespace segment of that family (the SES model's
/// `awsService.cloudFormationName`) and each resource's own noun — so the six sit beside that
/// service's classic types and its Mail Manager ones.
///
/// They live here, beside the arms that provision them, so the registry of recognised types
/// ([`crate::state::resource_types`]), the naming rules
/// ([`crate::state::template::declared_name_property`]) and the pre-deployment property
/// validation ([`crate::state::property_validation`]) each key their entry for one of these
/// types by the same const.
pub(in crate::state) const SES_CONFIGURATION_SET_EVENT_DESTINATION: &str =
    "AWS::SES::ConfigurationSetEventDestination";
pub(in crate::state) const SES_CONTACT_LIST: &str = "AWS::SES::ContactList";
pub(in crate::state) const SES_DEDICATED_IP_POOL: &str = "AWS::SES::DedicatedIpPool";
pub(in crate::state) const SES_MULTI_REGION_ENDPOINT: &str = "AWS::SES::MultiRegionEndpoint";
pub(in crate::state) const SES_TENANT: &str = "AWS::SES::Tenant";
pub(in crate::state) const SES_VDM_ATTRIBUTES: &str = "AWS::SES::VdmAttributes";

/// Amazon SES's signing name, which the v2 API signs with as the classic surface does
/// (`smithy_query(query="service_info")` for either model: `sigv4Name: ses`) — a name it SHARES
/// with that classic surface and with Mail Manager, which is why every call here NAMES the
/// operation it makes: the operation is what tells the claimants of that name apart in the
/// diagnostic a refusal is reported with.
const SESV2_SIGNING_NAME: &str = "ses";

/// The error code Amazon SES v2 answers for a resource it does not hold (`NotFoundException`,
/// the modelled 404 of its reads, writes and deletes).
const SESV2_NOT_FOUND: &str = "NotFoundException";

/// The collections of the v2 API these arms create in, as that model's `@http` URIs bind them
/// (`smithy_query(query="operation")`).
const SESV2_CONFIGURATION_SETS_URI: &str = "/v2/email/configuration-sets";
const SESV2_CONTACT_LISTS_URI: &str = "/v2/email/contact-lists";
const SESV2_DEDICATED_IP_POOLS_URI: &str = "/v2/email/dedicated-ip-pools";
const SESV2_MULTI_REGION_ENDPOINTS_URI: &str = "/v2/email/multi-region-endpoints";
const SESV2_TENANTS_URI: &str = "/v2/email/tenants";
const SESV2_ACCOUNT_URI: &str = "/v2/email/account";

/// The path segment a configuration set's event destinations are bound under
/// (`…/configuration-sets/{ConfigurationSetName}/event-destinations`).
const EVENT_DESTINATIONS_SEGMENT: &str = "event-destinations";

/// The sub-resource of the ACCOUNT the VDM configuration is bound to
/// (`PUT /v2/email/account/vdm`), and the member that call carries the whole configuration in.
const ACCOUNT_VDM_SEGMENT: &str = "vdm";
const VDM_ATTRIBUTES_MEMBER: &str = "VdmAttributes";

/// The member of that configuration that switches the facility on, and the two values its
/// `FeatureStatus` publishes (`smithy_query(query="shape", shape="VdmAttributes")`:
/// `VdmEnabled` is `@required`).
///
/// A stack that declares the type ASKS for the facility, so the create switches it on and the
/// delete switches it off again: the type publishes no property for the switch itself —
/// declaring the resource is the request — which is why these are this arm's values rather than
/// a declaration's.
const VDM_ENABLED_MEMBER: &str = "VdmEnabled";
const FEATURE_ENABLED: &str = "ENABLED";
const FEATURE_DISABLED: &str = "DISABLED";

/// The operations these arms call, as the v2 model names them.
const CREATE_CONFIGURATION_SET_EVENT_DESTINATION: &str = "CreateConfigurationSetEventDestination";
const GET_CONFIGURATION_SET_EVENT_DESTINATIONS: &str = "GetConfigurationSetEventDestinations";
const DELETE_CONFIGURATION_SET_EVENT_DESTINATION: &str = "DeleteConfigurationSetEventDestination";
const CREATE_CONTACT_LIST: &str = "CreateContactList";
const GET_CONTACT_LIST: &str = "GetContactList";
const DELETE_CONTACT_LIST: &str = "DeleteContactList";
const CREATE_DEDICATED_IP_POOL: &str = "CreateDedicatedIpPool";
const GET_DEDICATED_IP_POOL: &str = "GetDedicatedIpPool";
const DELETE_DEDICATED_IP_POOL: &str = "DeleteDedicatedIpPool";
const CREATE_MULTI_REGION_ENDPOINT: &str = "CreateMultiRegionEndpoint";
const GET_MULTI_REGION_ENDPOINT: &str = "GetMultiRegionEndpoint";
const DELETE_MULTI_REGION_ENDPOINT: &str = "DeleteMultiRegionEndpoint";
const CREATE_TENANT: &str = "CreateTenant";
const GET_TENANT: &str = "GetTenant";
const DELETE_TENANT: &str = "DeleteTenant";
const PUT_ACCOUNT_VDM_ATTRIBUTES: &str = "PutAccountVdmAttributes";
const GET_ACCOUNT: &str = "GetAccount";

/// The `TagList` member each of those creates takes its tags in — the usual `[{Key, Value}]`
/// list ([`UPPER_CASED_TAG`]).
const TAGS_MEMBER: &str = "Tags";

/// The members and properties these arms name.
const CONFIGURATION_SET_NAME_PROPERTY: &str = "ConfigurationSetName";
const EVENT_DESTINATION_PROPERTY: &str = "EventDestination";
const CONTACT_LIST_NAME_MEMBER: &str = "ContactListName";
const TENANT_NAME_MEMBER: &str = "TenantName";
const TENANT_MEMBER: &str = "Tenant";
const TENANT_ARN_MEMBER: &str = "TenantArn";
const DEDICATED_IP_POOL_MEMBER: &str = "DedicatedIpPool";
const ENDPOINT_ID_MEMBER: &str = "EndpointId";
const STATUS_MEMBER: &str = "Status";
const EVENT_DESTINATIONS_MEMBER: &str = "EventDestinations";
const NAME_MEMBER: &str = "Name";

/// The property each type takes the resource's NAME from, where neither naming convention
/// ([`crate::state::template::physical_name`]) finds it: the type's last segment plus `Name`
/// is `DedicatedIpPoolName`, `MultiRegionEndpointName` and
/// `ConfigurationSetEventDestinationName`, and no call of the owning API takes any of those.
/// (`AWS::SES::ContactList`'s `ContactListName` and `AWS::SES::Tenant`'s `TenantName` ARE the
/// convention, and `AWS::SES::VdmAttributes` names no resource at all: it is the account's
/// singleton.)
pub(in crate::state) const EVENT_DESTINATION_NAME_PROPERTY: &str = "EventDestinationName";
pub(in crate::state) const POOL_NAME_PROPERTY: &str = "PoolName";
pub(in crate::state) const ENDPOINT_NAME_PROPERTY: &str = "EndpointName";

/// The one READ-ONLY property `AWS::SES::VdmAttributes` publishes: the identifier of the
/// account's own VDM configuration, which that type's `Ref` returns and `Fn::GetAtt` reads.
/// Here, beside the arms that write that configuration, so the return-value catalogue that
/// computes the identifier
/// ([`crate::state::template::return_values`]) and these arms name the same member.
pub(in crate::state) const VDM_ATTRIBUTES_RESOURCE_ID_ATTRIBUTE: &str =
    "VdmAttributesResourceId";

/// The status `DeleteMultiRegionEndpoint` leaves an endpoint in while the owning service takes
/// it down (`smithy_query(query="shape", shape="Status")`: `DELETING`, beside `CREATING`,
/// `READY` and `FAILED`), which is the state an endpoint a teardown still finds reported is
/// being removed from — and so what a report carrying no status of its own is read as during
/// one.
const ENDPOINT_DELETING: &str = "DELETING";

/// Which of the six a resource type is, or `None` for a type that is none of them — which is
/// what leaves every other type to the answer [`super::provisioner_for`] already gave it.
pub(super) fn ses_v2_provisioner_for(resource_type: &str) -> Option<Resource> {
    match resource_type {
        SES_CONFIGURATION_SET_EVENT_DESTINATION => Some(Resource::EventDestination),
        SES_CONTACT_LIST => Some(Resource::ContactList),
        SES_DEDICATED_IP_POOL => Some(Resource::DedicatedIpPool),
        SES_MULTI_REGION_ENDPOINT => Some(Resource::MultiRegionEndpoint),
        SES_TENANT => Some(Resource::Tenant),
        SES_VDM_ATTRIBUTES => Some(Resource::VdmAttributes),
        _ => None,
    }
}

/// Every property of each type this file carries onto the owning API, so a declaration stating
/// one outside the set is REFUSED rather than reported as created without it
/// ([`refuse_unmapped_properties`]). A property IS the member of the same name on the create,
/// so this is also the mapping.
fn mapped_properties(resource_kind: Resource) -> &'static [&'static str] {
    match resource_kind {
        Resource::EventDestination => &[
            CONFIGURATION_SET_NAME_PROPERTY,
            EVENT_DESTINATION_NAME_PROPERTY,
            EVENT_DESTINATION_PROPERTY,
        ],
        Resource::ContactList => &[
            CONTACT_LIST_NAME_MEMBER,
            "Description",
            "Topics",
            TAGS_MEMBER,
        ],
        Resource::DedicatedIpPool => &[POOL_NAME_PROPERTY, "ScalingMode", TAGS_MEMBER],
        Resource::MultiRegionEndpoint => &[ENDPOINT_NAME_PROPERTY, "Details", TAGS_MEMBER],
        Resource::Tenant => &[TENANT_NAME_MEMBER, TAGS_MEMBER],
        Resource::VdmAttributes => &["DashboardAttributes", "GuardianAttributes"],
    }
}

/// Create the Amazon SES v2 resource a declaration of one of the six types asks for, so a
/// client that read the stack's outputs finds it in that service's own `Get…` and
/// `ListTagsForResource`.
///
/// Everything the declaration states is resolved by that service exactly as it is for a
/// client's own call: a name already in use, a scaling mode it does not admit, a route it
/// cannot serve — each is that service's refusal, which fails the resource and rolls the stack
/// back rather than publishing an identifier for a resource nothing holds.
pub(super) async fn create_ses_v2_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, mapped_properties(resource_kind))?;
    match resource_kind {
        Resource::EventDestination => create_event_destination(ctx, region, resource).await,
        Resource::ContactList => {
            let mut request = declared_members(&resource.properties, &["Description", "Topics"]);
            request.insert(
                CONTACT_LIST_NAME_MEMBER.to_string(),
                Value::String(resource.physical_resource_id.clone()),
            );
            push_tags(&mut request, resource, propagated);
            call_sesv2(
                ctx,
                region,
                CREATE_CONTACT_LIST,
                "POST",
                SESV2_CONTACT_LISTS_URI,
                Some(&Value::Object(request)),
            )
            .await?;
            // "Ref returns the contact list name", which is the physical id the list was
            // created under.
            Ok(Created::default())
        }
        Resource::DedicatedIpPool => {
            let mut request = declared_members(&resource.properties, &["ScalingMode"]);
            request.insert(
                POOL_NAME_PROPERTY.to_string(),
                Value::String(resource.physical_resource_id.clone()),
            );
            push_tags(&mut request, resource, propagated);
            call_sesv2(
                ctx,
                region,
                CREATE_DEDICATED_IP_POOL,
                "POST",
                SESV2_DEDICATED_IP_POOLS_URI,
                Some(&Value::Object(request)),
            )
            .await?;
            Ok(Created::default())
        }
        Resource::MultiRegionEndpoint => {
            let mut request = declared_members(&resource.properties, &["Details"]);
            request.insert(
                ENDPOINT_NAME_PROPERTY.to_string(),
                Value::String(resource.physical_resource_id.clone()),
            );
            push_tags(&mut request, resource, propagated);
            let answered = call_sesv2(
                ctx,
                region,
                CREATE_MULTI_REGION_ENDPOINT,
                "POST",
                SESV2_MULTI_REGION_ENDPOINTS_URI,
                Some(&Value::Object(request)),
            )
            .await?;
            // The endpoint's `EndpointId` is the owning service's to draw — the create takes no
            // member for one — so the attribute the type publishes is read off that create's own
            // answer, and a created endpoint it does not answer one for is a FAILED create
            // rather than one published without the id the type's `Fn::GetAtt` reads: the stack
            // would otherwise report a resource whose published id resolves to nothing, exactly
            // as a tenant with no ARN would. The `Status` it answers is the endpoint still being
            // provisioned and is not published at all: the `CREATING` -> `READY` move is a
            // transition that service's own clock owes and reports on its own read.
            let endpoint_id = reported_text(&answered, ENDPOINT_ID_MEMBER)
                .filter(|endpoint_id| !endpoint_id.is_empty())
                .ok_or_else(|| Refusal {
                    code: "InternalFailure".to_string(),
                    message: format!(
                        "the Amazon SES API v2 answered a created multi-region endpoint without \
                         {ENDPOINT_ID_MEMBER}"
                    ),
                })?;
            let mut attributes = BTreeMap::new();
            attributes.insert(ENDPOINT_ID_MEMBER.to_string(), endpoint_id);
            Ok(Created::attributes(attributes))
        }
        Resource::Tenant => {
            let mut request = Map::new();
            request.insert(
                TENANT_NAME_MEMBER.to_string(),
                Value::String(resource.physical_resource_id.clone()),
            );
            push_tags(&mut request, resource, propagated);
            let answered = call_sesv2(
                ctx,
                region,
                CREATE_TENANT,
                "POST",
                SESV2_TENANTS_URI,
                Some(&Value::Object(request)),
            )
            .await?;
            // The tenant's ARN carries the `TenantId` that service drew beside the name, so the
            // `Arn` the type publishes is READ OFF the create's own answer rather than composed
            // here: the ARN a stack publishes and the one `GetTenant` and `ListTenants` report
            // are then one value, which is also what makes the stack's tags readable through
            // `ListTagsForResource` on it.
            let arn = reported_text(&answered, TENANT_ARN_MEMBER).ok_or_else(|| Refusal {
                code: "InternalFailure".to_string(),
                message: format!(
                    "the Amazon SES API v2 answered a created tenant without {TENANT_ARN_MEMBER}"
                ),
            })?;
            let mut attributes = BTreeMap::new();
            attributes.insert("Arn".to_string(), arn);
            Ok(Created::attributes(attributes))
        }
        Resource::VdmAttributes => {
            put_account_vdm_attributes(ctx, region, declared_vdm_attributes(resource)).await?;
            Ok(Created::default())
        }
    }
}

/// Create the event destination an `AWS::SES::ConfigurationSetEventDestination` declares, ON
/// the configuration set its own declaration names: the destination is a child of that set —
/// every call about one binds the set as a path label and the destination's own name beside it
/// — so the set is read off the declaration rather than from this resource's physical id.
///
/// The declared destination document IS `CreateConfigurationSetEventDestination`'s own
/// `EventDestination`, member for member, with the one member the type publishes INSIDE it that
/// the call takes beside it dropped: the destination's `Name` is the call's own
/// `EventDestinationName`, so it does not travel twice.
async fn create_event_destination(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    let configuration_set = required_property(resource, CONFIGURATION_SET_NAME_PROPERTY)?;
    let mut request = Map::new();
    request.insert(
        EVENT_DESTINATION_NAME_PROPERTY.to_string(),
        Value::String(resource.physical_resource_id.clone()),
    );
    if let Some(declared) = resource.properties.get(EVENT_DESTINATION_PROPERTY) {
        request.insert(
            EVENT_DESTINATION_PROPERTY.to_string(),
            without_member(declared, NAME_MEMBER),
        );
    }
    call_sesv2(
        ctx,
        region,
        CREATE_CONFIGURATION_SET_EVENT_DESTINATION,
        "POST",
        &event_destinations_uri(&configuration_set),
        Some(&Value::Object(request)),
    )
    .await?;
    // "Ref returns the event destination id", which for this type is the destination's own
    // name: that is the value `GetConfigurationSetEventDestinations` reports it under and the
    // handle every later call on it takes, and it is this resource's physical id.
    Ok(Created::default())
}

/// Delete the Amazon SES v2 resource a stack created, by the name it was created under — this
/// resource's physical id — or, for the VDM configuration, by switching the facility the stack
/// asked for back off.
///
/// One that service no longer holds (`NotFoundException`, judged on the CODE and never on a
/// message that carries the request's own values) is already in the state the delete asks for.
/// The whole record is passed because an EVENT DESTINATION is addressed by the configuration
/// set that holds it beside its own name, and only the declaration carries that set.
pub(super) async fn delete_ses_v2_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let name = resource.physical_resource_id.clone();
    let answered = match resource_kind {
        Resource::EventDestination => {
            let configuration_set = required_property(resource, CONFIGURATION_SET_NAME_PROPERTY)?;
            call_sesv2(
                ctx,
                region,
                DELETE_CONFIGURATION_SET_EVENT_DESTINATION,
                "DELETE",
                &event_destination_uri(&configuration_set, &name),
                None,
            )
            .await
        }
        Resource::ContactList => {
            call_sesv2(
                ctx,
                region,
                DELETE_CONTACT_LIST,
                "DELETE",
                &named_uri(SESV2_CONTACT_LISTS_URI, &name),
                None,
            )
            .await
        }
        Resource::DedicatedIpPool => {
            call_sesv2(
                ctx,
                region,
                DELETE_DEDICATED_IP_POOL,
                "DELETE",
                &named_uri(SESV2_DEDICATED_IP_POOLS_URI, &name),
                None,
            )
            .await
        }
        Resource::MultiRegionEndpoint => {
            call_sesv2(
                ctx,
                region,
                DELETE_MULTI_REGION_ENDPOINT,
                "DELETE",
                &named_uri(SESV2_MULTI_REGION_ENDPOINTS_URI, &name),
                None,
            )
            .await
        }
        Resource::Tenant => {
            // A tenant's delete is bound to a sub-resource of the collection and takes the
            // tenant's name in its BODY (`POST /v2/email/tenants/delete`), not as a path label.
            let request = ::serde_json::json!({ TENANT_NAME_MEMBER: name });
            call_sesv2(
                ctx,
                region,
                DELETE_TENANT,
                "POST",
                &format!("{SESV2_TENANTS_URI}/delete"),
                Some(&request),
            )
            .await
        }
        // The account's VDM configuration is not a resource a delete takes away: the facility
        // the stack asked for is switched back OFF, which is the state the account was in
        // before the stack declared it — and the sub-attributes go with it, because this call
        // addresses the configuration as a whole.
        Resource::VdmAttributes => {
            let mut attributes = Map::new();
            attributes.insert(
                VDM_ENABLED_MEMBER.to_string(),
                Value::String(FEATURE_DISABLED.to_string()),
            );
            return put_account_vdm_attributes(ctx, region, attributes).await;
        }
    };
    match answered {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == SESV2_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The resource's configuration as Amazon SES v2 reports it, for drift detection: that
/// service's own read of the resource the declaration addresses, under the property names the
/// type declares those members as. One it no longer holds was deleted, which is what `None`
/// reports.
///
/// A property the read does not report is not evidence of anything ([`super::drift`]), which is
/// why only the members each read really answers are mapped.
pub(super) async fn describe_ses_v2_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    resource: &StoredResource,
) -> Result<Option<Value>, Refusal> {
    let name = resource.physical_resource_id.clone();
    match resource_kind {
        Resource::EventDestination => {
            let configuration_set = required_property(resource, CONFIGURATION_SET_NAME_PROPERTY)?;
            let Some(answered) =
                read_event_destinations(ctx, region, &configuration_set).await?
            else {
                return Ok(None);
            };
            // The read answers the set's destinations as a list, so the one this resource is
            // has to be found in it by its own name; a set that no longer carries it carries
            // this resource no longer either.
            let Some(reported) = answered
                .get(EVENT_DESTINATIONS_MEMBER)
                .and_then(Value::as_array)
                .and_then(|destinations| {
                    destinations.iter().find(|destination| {
                        reported_text(destination, NAME_MEMBER).as_deref() == Some(name.as_str())
                    })
                })
            else {
                return Ok(None);
            };
            let mut properties = Map::new();
            properties.insert(
                CONFIGURATION_SET_NAME_PROPERTY.to_string(),
                Value::String(configuration_set),
            );
            properties.insert(
                EVENT_DESTINATION_NAME_PROPERTY.to_string(),
                Value::String(name),
            );
            properties.insert(
                EVENT_DESTINATION_PROPERTY.to_string(),
                without_member(reported, NAME_MEMBER),
            );
            Ok(Some(Value::Object(properties)))
        }
        Resource::ContactList => Ok(read_contact_list(ctx, region, &name).await?.map(|list| {
            reported_as_properties(
                &list,
                &[
                    (CONTACT_LIST_NAME_MEMBER, CONTACT_LIST_NAME_MEMBER),
                    ("Description", "Description"),
                    ("Topics", "Topics"),
                ],
            )
        })),
        Resource::DedicatedIpPool => Ok(read_dedicated_ip_pool(ctx, region, &name)
            .await?
            .map(|answered| {
                let pool = answered
                    .get(DEDICATED_IP_POOL_MEMBER)
                    .cloned()
                    .unwrap_or(Value::Null);
                reported_as_properties(
                    &pool,
                    &[
                        (POOL_NAME_PROPERTY, POOL_NAME_PROPERTY),
                        ("ScalingMode", "ScalingMode"),
                    ],
                )
            })),
        Resource::MultiRegionEndpoint => Ok(read_multi_region_endpoint(ctx, region, &name)
            .await?
            .map(|endpoint| {
                reported_as_properties(
                    &endpoint,
                    &[(ENDPOINT_NAME_PROPERTY, ENDPOINT_NAME_PROPERTY)],
                )
            })),
        Resource::Tenant => Ok(read_tenant(ctx, region, &name).await?.map(|answered| {
            let tenant = answered.get(TENANT_MEMBER).cloned().unwrap_or(Value::Null);
            reported_as_properties(&tenant, &[(TENANT_NAME_MEMBER, TENANT_NAME_MEMBER)])
        })),
        // The account's VDM configuration is reported by the account's own read, under the two
        // properties the type publishes; an account whose VDM facility is off holds the
        // configuration the stack declared no longer, which is what `None` reports.
        Resource::VdmAttributes => {
            let answered = call_sesv2(ctx, region, GET_ACCOUNT, "GET", SESV2_ACCOUNT_URI, None)
                .await?;
            let reported = answered
                .get(VDM_ATTRIBUTES_MEMBER)
                .cloned()
                .unwrap_or(Value::Null);
            if reported_text(&reported, VDM_ENABLED_MEMBER).as_deref() != Some(FEATURE_ENABLED) {
                return Ok(None);
            }
            Ok(Some(reported_as_properties(
                &reported,
                &[
                    ("DashboardAttributes", "DashboardAttributes"),
                    ("GuardianAttributes", "GuardianAttributes"),
                ],
            )))
        }
    }
}

/// Whether a multi-region endpoint is the terminal `READY` state yet is the OWNING service's
/// to report, and nothing CloudFormation does brings it about: `CreateMultiRegionEndpoint`
/// answers the endpoint's own `Status` and `EndpointId`, and the `CREATING` -> `READY` move is
/// a transition that service's own clock owes and materialises on its own read — so the stack
/// publishes the identifier that create answered and a client observes the move through that
/// service, rather than this arm reading the status back into an attribute nothing refreshes.
///
/// What this arm DOES answer about is the teardown: `DeleteMultiRegionEndpoint` leaves the
/// endpoint reported `DELETING` while that service takes it down, so the stack's deletion is
/// held open until it no longer holds the endpoint ([`multi_region_endpoint_removal`]).
///
/// What one read of a multi-region endpoint a stack DELETED says about that teardown: the
/// deletion is finished once that service no longer holds the endpoint.
pub(super) async fn multi_region_endpoint_removal(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Removal, Refusal> {
    match read_multi_region_endpoint(ctx, region, physical_resource_id).await? {
        None => Ok(Removal::Gone),
        Some(reported) => Ok(Removal::Pending(
            reported_text(&reported, STATUS_MEMBER)
                .unwrap_or_else(|| ENDPOINT_DELETING.to_string()),
        )),
    }
}

/// The whole VDM configuration a declaration of `AWS::SES::VdmAttributes` asks for: the
/// facility switched ON — declaring the resource IS that request, the type publishing no
/// property for the switch — with the Dashboard and Guardian sub-attributes the declaration
/// states beside it, each the structure that call's own member takes.
fn declared_vdm_attributes(resource: &StoredResource) -> Map<String, Value> {
    let mut attributes = declared_members(
        &resource.properties,
        &["DashboardAttributes", "GuardianAttributes"],
    );
    attributes.insert(
        VDM_ENABLED_MEMBER.to_string(),
        Value::String(FEATURE_ENABLED.to_string()),
    );
    attributes
}

/// Write `attributes` as the account's whole VDM configuration: `PUT /v2/email/account/vdm`
/// addresses that sub-resource as a whole, so what the request states is what the account holds
/// afterwards.
async fn put_account_vdm_attributes(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    attributes: Map<String, Value>,
) -> Result<(), Refusal> {
    let request = ::serde_json::json!({ VDM_ATTRIBUTES_MEMBER: Value::Object(attributes) });
    call_sesv2(
        ctx,
        region,
        PUT_ACCOUNT_VDM_ATTRIBUTES,
        "PUT",
        &format!("{SESV2_ACCOUNT_URI}/{ACCOUNT_VDM_SEGMENT}"),
        Some(&request),
    )
    .await?;
    Ok(())
}

/// The destinations Amazon SES v2 reports for one configuration set, or `None` where it holds
/// no such set — judged on that service's own not-found CODE.
async fn read_event_destinations(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    configuration_set: &str,
) -> Result<Option<Value>, Refusal> {
    read(
        ctx,
        region,
        GET_CONFIGURATION_SET_EVENT_DESTINATIONS,
        &event_destinations_uri(configuration_set),
    )
    .await
}

/// That service's own report of one contact list, or `None` where it holds none under the name.
async fn read_contact_list(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> Result<Option<Value>, Refusal> {
    read(
        ctx,
        region,
        GET_CONTACT_LIST,
        &named_uri(SESV2_CONTACT_LISTS_URI, name),
    )
    .await
}

/// That service's own report of one dedicated IP pool, or `None` where it holds none.
async fn read_dedicated_ip_pool(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> Result<Option<Value>, Refusal> {
    read(
        ctx,
        region,
        GET_DEDICATED_IP_POOL,
        &named_uri(SESV2_DEDICATED_IP_POOLS_URI, name),
    )
    .await
}

/// That service's own report of one multi-region endpoint, or `None` where the Region holds
/// none under the name.
async fn read_multi_region_endpoint(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> Result<Option<Value>, Refusal> {
    read(
        ctx,
        region,
        GET_MULTI_REGION_ENDPOINT,
        &named_uri(SESV2_MULTI_REGION_ENDPOINTS_URI, name),
    )
    .await
}

/// That service's own report of one tenant, or `None` where the account holds none under the
/// name. The read is bound to a sub-resource of the collection and takes the name in its BODY
/// (`POST /v2/email/tenants/get`), not as a path label.
async fn read_tenant(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> Result<Option<Value>, Refusal> {
    let request = ::serde_json::json!({ TENANT_NAME_MEMBER: name });
    match call_sesv2(
        ctx,
        region,
        GET_TENANT,
        "POST",
        &format!("{SESV2_TENANTS_URI}/get"),
        Some(&request),
    )
    .await
    {
        Ok(answered) => Ok(Some(answered)),
        Err(refusal) if refusal.code == SESV2_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// One GET of that service, answering `None` for a resource it does not hold — judged on the
/// not-found CODE its reads model and never on a message, which carries the request's own name.
async fn read(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    operation: &str,
    uri: &str,
) -> Result<Option<Value>, Refusal> {
    match call_sesv2(ctx, region, operation, "GET", uri, None).await {
        Ok(answered) => Ok(Some(answered)),
        Err(refusal) if refusal.code == SESV2_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// Call one operation of the Amazon SES API v2 on the `restJson1` wire its model declares,
/// naming the operation so a refusal is reported the way that service's own SDK raises it —
/// which is also what identifies this surface among the ones sharing the `ses` signing name.
async fn call_sesv2(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    operation: &str,
    method: &'static str,
    uri: &str,
    body: Option<&Value>,
) -> Result<Value, Refusal> {
    call_rest_json_named(
        ctx,
        SESV2_SIGNING_NAME,
        region,
        operation,
        method,
        uri,
        body,
    )
    .await
}

/// Put the tags this resource carries on the request, as the `TagList` of `{Key, Value}` pairs
/// each of those creates takes: the ones its declaration asks for beside the ones
/// CloudFormation gives every resource it creates — the set a client then reads back with that
/// service's own `ListTagsForResource`.
fn push_tags(
    request: &mut Map<String, Value>,
    resource: &StoredResource,
    propagated: &[(String, String)],
) {
    let tags = tags_of(&resource.properties, propagated);
    if !tags.is_empty() {
        request.insert(
            TAGS_MEMBER.to_string(),
            tags_as_list(&tags, UPPER_CASED_TAG),
        );
    }
}

/// `document` without the member `member`, for a document that has one — and `document` itself
/// for anything else, since a value that is no object carries no member to drop.
fn without_member(document: &Value, member: &str) -> Value {
    match document {
        Value::Object(members) => {
            let mut kept = members.clone();
            kept.remove(member);
            Value::Object(kept)
        }
        value => value.clone(),
    }
}

/// The URI one named resource of a collection is addressed at: the collection plus the name as
/// that operation's `@httpLabel`, escaped as a single path segment ([`percent_encoded`]) so a
/// name carrying URI structure addresses one resource rather than another path.
fn named_uri(collection: &str, name: &str) -> String {
    format!("{collection}/{}", percent_encoded(name))
}

/// The URI a configuration set's event destinations are addressed at.
fn event_destinations_uri(configuration_set: &str) -> String {
    format!(
        "{}/{EVENT_DESTINATIONS_SEGMENT}",
        named_uri(SESV2_CONFIGURATION_SETS_URI, configuration_set)
    )
}

/// The URI ONE event destination of a configuration set is addressed at.
fn event_destination_uri(configuration_set: &str, name: &str) -> String {
    named_uri(&event_destinations_uri(configuration_set), name)
}
