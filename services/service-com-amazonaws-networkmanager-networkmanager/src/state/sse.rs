// SPDX-License-Identifier: CC0-1.0

//! The stored SSE CONNECTS of this account, the attachments that join one to a transit
//! gateway, and the routes a connect holds in one Region.
//!
//! An SSE connect "sends traffic from your Amazon Web Services Transit Gateway or Amazon Web
//! Services Cloud WAN network through a third-party Security Service Edge (SSE) provider for
//! inspection, policy enforcement, and internet egress" (`smithy_query query="doc"
//! shape="CreateSseConnect"`). It is a resource of its own — an id, an ARN, a description,
//! the SSE provider it peers with, the Regions it peers in, a state and tags — held by the
//! account rather than by a global network, and "you can create one SSE connect for each SSE
//! provider in your account" (same doc), which is what makes a second connect of one
//! provider a conflict.
//!
//! A connect carries its traffic for one of two kinds of attached network, and each kind is
//! attached differently:
//!
//! * a TRANSIT GATEWAY, by an SSE connect transit gateway attachment — a resource of its own
//!   with an id, an ARN and tags, held here ([`SseConnectTransitGatewayAttachmentRecord`]),
//!   which sits "in the Region of the transit gateway, which doesn't need to be one of the
//!   Regions of the SSE connect" (`smithy_query query="doc"
//!   shape="CreateSseConnectTransitGatewayAttachment"`);
//! * a CLOUD WAN CORE NETWORK, by an ordinary core network ATTACHMENT
//!   ([`AttachmentDetail::SseConnect`]) whose attached resource is the SSE connect itself, so
//!   it is listed, tagged, accepted, rejected and deleted by the operations every other
//!   attachment of a core network goes through. "A core network uses a single attachment to
//!   an SSE connect for all Regions, so you don't specify an edge location" (`smithy_query
//!   query="doc" shape="CreateSseConnectAttachment"`).
//!
//! Like every record of this service, a state is not a field but a function of what is
//! stored and the clock ([`SseConnectRecord::state_at`]), so reporting one never writes, and
//! the routes a connect holds in a Region are computed from the connect and its attachments
//! ([`ComAmazonawsNetworkmanagerNetworkmanagerState::sse_connect_routes`]) rather than
//! stored a second time.

use super::*;

/// See [`GLOBAL_NETWORK_KIND`]. The model constrains an SSE connect's id itself:
/// `SseConnectId` carries `pattern ^sse-connect-[0-9a-f]{8,17}$` (`smithy_query
/// shape=SseConnectId`), which the 17 hex digits of
/// [`ComAmazonawsNetworkmanagerNetworkmanagerState::next_id`] satisfy. One name serves the id
/// prefix (`sse-connect-<hex>`) and the ARN resource type (`sse-connect/<id>`), which is the
/// one the modelled `SseConnectArn` spells
/// (`^arn:aws[a-z-]*:networkmanager::[0-9]{12}:sse-connect/sse-connect-[0-9a-f]{8,17}$`,
/// `smithy_query shape=SseConnectArn`).
pub const SSE_CONNECT_KIND: &str = "sse-connect";

/// The ARN resource type of an SSE connect TRANSIT GATEWAY ATTACHMENT, which the modelled
/// `SseConnectTransitGatewayAttachmentArn` spells
/// (`^arn:aws[a-z-]*:networkmanager::[0-9]{12}:sse-connect-tgw-attachment/sse-connect-tgw-attach-[0-9a-f]{17}$`,
/// `smithy_query shape=SseConnectTransitGatewayAttachmentArn`). Unlike every other kind of
/// this service the ARN resource type and the ID PREFIX differ, so this kind carries two
/// names: this one names the ARN resource type and the `ResourceType` a refusal reports, and
/// [`SSE_CONNECT_TRANSIT_GATEWAY_ATTACHMENT_ID_PREFIX`] the id.
pub const SSE_CONNECT_TRANSIT_GATEWAY_ATTACHMENT_KIND: &str = "sse-connect-tgw-attachment";

/// The id prefix of an SSE connect transit gateway attachment: `SseConnectTransitGatewayAttachmentId`
/// carries `pattern ^sse-connect-tgw-attach-[0-9a-f]{17}$` (`smithy_query
/// shape=SseConnectTransitGatewayAttachmentId`) — exactly 17 digits, which is the width
/// [`ComAmazonawsNetworkmanagerNetworkmanagerState::next_id`] mints. See
/// [`SSE_CONNECT_TRANSIT_GATEWAY_ATTACHMENT_KIND`].
pub const SSE_CONNECT_TRANSIT_GATEWAY_ATTACHMENT_ID_PREFIX: &str = "sse-connect-tgw-attach";

/// The TERMINAL state of an SSE connect, and of one of its transit gateway attachments, that
/// has been deleted: one of `SseConnectState`'s and
/// `SseConnectTransitGatewayAttachmentState`'s own values (`smithy_query
/// shape=SseConnectState,SseConnectTransitGatewayAttachmentState`, mirrored in
/// `ops::types::SSE_CONNECT_STATE_VALUES` and its sibling), which carry CREATING, AVAILABLE,
/// UPDATING, FAILED, DELETING and DELETED, the first five being [`STATE_CREATING`],
/// [`STATE_AVAILABLE`], [`STATE_UPDATING`] and the two below, shared with the resources
/// beside them.
///
/// Nothing here reports it: a delete REMOVES the record it answers
/// ([`STATE_DELETING`], the way every other delete of this service reports what it removed),
/// so a later read of that id finds nothing rather than a deleted resource.
pub const SSE_CONNECT_STATE_DELETED: &str = "DELETED";

/// The state an SSE connect, or one of its transit gateway attachments, is in when the
/// request this service took could not be carried out. Nothing here reports it either: every
/// connect and attachment this service accepts is one it can keep, so none of them fails.
pub const SSE_CONNECT_STATE_FAILED: &str = "FAILED";

/// The statuses of the link between an SSE connect and the account the caller holds with the
/// SSE provider: "PENDING – Account linking is in progress. LINKED – Account linking is
/// complete. NOT_LINKED – The SSE connect isn't linked to an account with the SSE provider."
/// (`smithy_query query="doc" shape="SseConnect" member="PartnerLinkStatus"`, mirrored in
/// `ops::types::SSE_CONNECT_PARTNER_LINK_STATUS_VALUES`).
///
/// The link is "separate from the state of the SSE connect" (same doc) and no operation of
/// this service performs it, so it is the OTHER transition the clock owes a new connect: a
/// connect answers `PENDING` while the linking a create starts is in flight and `LINKED`
/// once it has fallen due ([`SseConnectRecord::partner_link_status_at`]).
/// `NOT_LINKED` is never reported: a connect this service created always has the account the
/// create ran as behind it.
pub const PARTNER_LINK_PENDING: &str = "PENDING";
/// See [`PARTNER_LINK_PENDING`].
pub const PARTNER_LINK_LINKED: &str = "LINKED";
/// See [`PARTNER_LINK_PENDING`].
pub const PARTNER_LINK_NOT_LINKED: &str = "NOT_LINKED";

/// The health of the peering between an SSE connect and the SSE provider in one Region:
/// `SseConnectPeerHealthStatus` carries HEALTHY and UNHEALTHY (`smithy_query
/// shape=SseConnectPeerHealthStatus`, mirrored in
/// `ops::types::SSE_CONNECT_PEER_HEALTH_STATUS_VALUES`).
///
/// A Region reports this once its peering is up — the transition the clock owes the Region,
/// which is what [`SseRegionRecord::healthy_at`] holds — and reports NO health before that:
/// the peering does not exist yet, so its health is not something this service knows rather
/// than something it knows to be bad. UNHEALTHY is never reported: every peering this service
/// brings up is one it keeps, the position [`ASSOCIATION_STATE_ASSOCIATING`] takes for a
/// context store's associations.
pub const PEER_HEALTH_HEALTHY: &str = "HEALTHY";
/// See [`PEER_HEALTH_HEALTHY`].
pub const PEER_HEALTH_UNHEALTHY: &str = "UNHEALTHY";

/// How the caller subscribes to the SSE provider: "BRING_YOUR_OWN_LICENSE – You have an
/// agreement directly with the SSE provider. This is the default. AWS_MARKETPLACE – You
/// subscribed to the SSE provider through Amazon Web Services Marketplace." (`smithy_query
/// query="doc" shape="CreateSseConnectRequest" member="SseLicenseModel"`, the two values of
/// `SseLicenseModel`, mirrored in `ops::types::SSE_LICENSE_MODEL_VALUES`).
///
/// The model declares no `@default` on the member, so the DEFAULT the documentation names is
/// applied here: a create that names no license model is stored as bringing its own.
pub const SSE_LICENSE_MODEL_BRING_YOUR_OWN: &str = "BRING_YOUR_OWN_LICENSE";

/// The two sources of the traffic an SSE connect route applies to: "SSE – Traffic that the
/// SSE connect receives from the SSE provider. ATTACHED_NETWORK – Traffic that the SSE
/// connect receives from an attached transit gateway or core network." (`smithy_query
/// query="doc" shape="SseConnectRoute" member="Source"`, the two values of
/// `SseConnectRouteSource`, mirrored in `ops::types::SSE_CONNECT_ROUTE_SOURCE_VALUES`).
pub const SSE_ROUTE_SOURCE_SSE: &str = "SSE";
/// See [`SSE_ROUTE_SOURCE_SSE`].
pub const SSE_ROUTE_SOURCE_ATTACHED_NETWORK: &str = "ATTACHED_NETWORK";

/// The kinds of route that lead TO the SSE provider: "DEFAULT – A default route that sends
/// traffic from your network to the SSE provider. SNAT – A route for the source NAT (SNAT)
/// prefixes that the SSE provider assigned to your account." (`smithy_query query="doc"
/// shape="SseRouteSseDestination" member="SseRouteType"`, the two values of `SseRouteType`,
/// mirrored in `ops::types::SSE_ROUTE_TYPE_VALUES`).
///
/// Only [`SSE_ROUTE_TYPE_DEFAULT`] is reported: a SNAT route carries the prefixes the
/// THIRD-PARTY provider assigned to the account, of which this service holds none — the
/// position [`ComAmazonawsNetworkmanagerNetworkmanagerState::telemetry_resources`] takes for
/// the connections of a registered gateway — so no SNAT route is invented for a connect whose
/// provider has handed this emulator no prefixes.
pub const SSE_ROUTE_TYPE_DEFAULT: &str = "DEFAULT";
/// See [`SSE_ROUTE_TYPE_DEFAULT`].
pub const SSE_ROUTE_TYPE_SNAT: &str = "SNAT";

/// The prefixes a default route carries, one per address family: "The attachment propagates
/// default routes (`0.0.0.0/0` and `::/0`)" (`smithy_query query="doc"
/// shape="CreateSseConnectAttachment"`).
pub const DEFAULT_ROUTE_BLOCKS: [&str; 2] = ["0.0.0.0/0", "::/0"];

/// How many SSE connects this account may hold here.
///
/// CHOSEN, like [`MAX_CONTEXT_STORES_PER_GLOBAL_NETWORK`]: AWS publishes no number and the
/// model carries none, so this bound exists only so that repeated creates cannot grow the
/// store without end. One connect per SSE provider is the documented rule
/// ([`SseConnectRecord`]), but `SseVendor` is a free-form string of 1 to 64 characters
/// (`smithy_query shape=SseVendor`), so the provider name alone bounds nothing.
/// `CreateSseConnect` models a `ServiceQuotaExceededException` (`smithy_query
/// query="operation" operation="CreateSseConnect"`), so reaching this is answered with that
/// modelled error (HTTP 402) and stores nothing.
pub const MAX_SSE_CONNECTS: usize = 100;

/// See [`LIMIT_GLOBAL_NETWORKS_PER_ACCOUNT`]; the quota [`MAX_SSE_CONNECTS`] bounds.
pub const LIMIT_SSE_CONNECTS_PER_ACCOUNT: &str = "sse-connects-per-account";

/// How many transit gateway attachments one SSE connect may hold here. CHOSEN for the reason
/// [`MAX_SSE_CONNECTS`] is; `CreateSseConnectTransitGatewayAttachment` models a
/// `ServiceQuotaExceededException` too, so reaching it is answered with that modelled error
/// (HTTP 402) and stores nothing.
pub const MAX_TRANSIT_GATEWAY_ATTACHMENTS_PER_SSE_CONNECT: usize = 100;

/// See [`LIMIT_GLOBAL_NETWORKS_PER_ACCOUNT`]; the quota
/// [`MAX_TRANSIT_GATEWAY_ATTACHMENTS_PER_SSE_CONNECT`] bounds.
pub const LIMIT_TRANSIT_GATEWAY_ATTACHMENTS_PER_SSE_CONNECT: &str =
    "transit-gateway-attachments-per-sse-connect";

/// See [`FIELD_CORE_NETWORK_ID`]: the same lowerCamelCase spelling of the request member, for
/// the references and values the SSE connect operations carry.
pub const FIELD_SSE_CONNECT_ID: &str = "sseConnectId";
/// See [`FIELD_SSE_CONNECT_ID`].
pub const FIELD_SSE_CONNECT_ARN: &str = "sseConnectArn";
/// See [`FIELD_SSE_CONNECT_ID`].
pub const FIELD_SSE_REGIONS: &str = "sseRegions";
/// See [`FIELD_SSE_CONNECT_ID`].
pub const FIELD_SSE_VENDOR: &str = "sseVendor";
/// See [`FIELD_SSE_CONNECT_ID`]: the Region one read of an SSE connect's routes is addressed
/// at.
pub const FIELD_REGION_NAME: &str = "regionName";
/// See [`FIELD_SSE_CONNECT_ID`]: the member an update that asks for no change at all names.
pub const FIELD_DESCRIPTION: &str = "description";

/// The message a `DryRunOperation` (HTTP 412) carries: the operation's own documentation of
/// that outcome — "You have the required permissions. You specified the DryRun parameter, so
/// the request didn't run." (`smithy_query shape=DryRunOperation`).
///
/// Fixed and request-INDEPENDENT, like [`RESOURCE_NOT_FOUND_MESSAGE`]: every request that
/// would have succeeded answers the same sentence, whichever operation it arrived on and
/// whatever it asked for.
pub const DRY_RUN_MESSAGE: &str = "You have the required permissions. You specified the DryRun parameter, so the request didn't run.";

/// Whether a request asked for a DRY RUN: "Checks whether you have the required permissions
/// for the action, without actually making the request, and provides an error response"
/// (`smithy_query query="doc" shape="CreateSseConnectRequest" member="DryRun"`). The member
/// defaults to false, so a request that leaves it out asks for the action itself.
pub fn requested_dry_run(dry_run: Option<bool>) -> bool {
    dry_run.unwrap_or(false)
}

/// The modelled `DryRunOperation` (HTTP 412) a request that asked for a dry run and would
/// have SUCCEEDED answers: "If you have the required permissions, the error response is
/// DryRunOperation" (`smithy_query query="doc" shape="CreateSseConnectRequest"
/// member="DryRun"`).
///
/// Every caller refuses the dry run only after the request has been read against stored state
/// — the references it carries, the states they are in, the conflicts and the quotas — so a
/// request that would have FAILED answers the failure it would have had, and one that reaches
/// here has written nothing and writes nothing.
pub fn dry_run_refusal() -> DryRunOperation {
    DryRunOperation {
        message: DRY_RUN_MESSAGE.to_string(),
    }
}

/// The Regions an SSE provider is available in here, which `ListSSERegions` reports and the
/// Regions of an SSE connect are judged against.
///
/// WHICH Regions a given third-party provider serves is the provider's own business: the model
/// carries no catalog — `SseVendor` is a free-form string and `ExternalRegionCode` any name of
/// 1 to 63 characters (`smithy_query shape=SseVendor,ExternalRegionCode`) — and this emulator
/// reaches no provider, so it presents every SSE provider as available in the Regions it knows
/// AWS to have, and in no others. The list is the commercial partition's Region codes (AWS
/// "Regions and Availability Zones" documentation); a provider that a real account could not
/// reach in one of them is a difference this emulator cannot know, while a Region that is no
/// Region at all is one it can.
///
/// The catalog is used by exactly two things, so the two cannot disagree: `ListSSERegions`
/// reports it for every provider, and the creates and updates that store the Regions of a
/// connect refuse any Region outside it ([`check_sse_region`]) — "the SSE provider must be
/// available in each Amazon Web Services Region that you specify. To find these Regions, use
/// ListSSERegions" (`smithy_query query="doc" shape="CreateSseConnect"`).
pub const SSE_PROVIDER_REGIONS: [&str; 30] = [
    "af-south-1",
    "ap-east-1",
    "ap-northeast-1",
    "ap-northeast-2",
    "ap-northeast-3",
    "ap-south-1",
    "ap-south-2",
    "ap-southeast-1",
    "ap-southeast-2",
    "ap-southeast-3",
    "ap-southeast-4",
    "ca-central-1",
    "ca-west-1",
    "eu-central-1",
    "eu-central-2",
    "eu-north-1",
    "eu-south-1",
    "eu-south-2",
    "eu-west-1",
    "eu-west-2",
    "eu-west-3",
    "il-central-1",
    "me-central-1",
    "me-south-1",
    "sa-east-1",
    "us-east-1",
    "us-east-2",
    "us-west-1",
    "us-west-2",
    "mx-central-1",
];

/// Check one Region a request asks an SSE connect to peer in against
/// [`SSE_PROVIDER_REGIONS`], and against the Regions the same request already named.
///
/// `named` is what the request has named so far, which a Region is checked against so that a
/// list naming one Region twice is refused rather than stored as two peerings of one Region:
/// the Regions of a connect are the Regions it peers the provider in, so one of them appears
/// once.
///
/// The `Reason` is [`VALIDATION_REASON_OTHER`] for a Region outside the catalog — the member
/// satisfies every modelled constraint, it is the provider that is not there — and
/// [`REASON_FIELD_VALIDATION_FAILED`] for a repeat, which is the value the member carried
/// being wrong in itself.
pub fn check_sse_region(
    member: &str,
    vendor: &str,
    named: &BTreeSet<&str>,
    region: &str,
) -> Result<(), ValidationException> {
    if !SSE_PROVIDER_REGIONS.contains(&region) {
        return Err(field_rejection(
            member,
            VALIDATION_REASON_OTHER,
            format!("the SSE provider {vendor} is not available in {region}"),
        ));
    }
    if named.contains(region) {
        return Err(field_rejection(
            member,
            REASON_FIELD_VALIDATION_FAILED,
            format!("{region} is named more than once"),
        ));
    }
    Ok(())
}

/// Read the whole `SseRegions` list a create or an update carries, in the order it was given:
/// every Region is checked by [`check_sse_region`] before any of them is stored.
pub fn check_sse_regions(
    member: &str,
    vendor: &str,
    requested: &[String],
) -> Result<(), ValidationException> {
    let mut named: BTreeSet<&str> = BTreeSet::new();
    for region in requested {
        check_sse_region(member, vendor, &named, region)?;
        named.insert(region.as_str());
    }
    Ok(())
}

/// One Region an SSE connect peers with the SSE provider in: its name, and when that peering
/// comes up.
#[derive(Debug, Clone)]
pub struct SseRegionRecord {
    /// The Region's name, an `ExternalRegionCode` of [`SSE_PROVIDER_REGIONS`].
    pub name: String,
    /// The instant the peering with the provider in this Region is up, which is the
    /// transition the clock owes the Region the create or the update that added it started.
    /// Before it the Region reports NO peer health (see [`PEER_HEALTH_HEALTHY`]).
    pub healthy_at: SystemTime,
}

impl SseRegionRecord {
    /// The modelled `SseConnectSseRegion` for this Region as of `now`.
    pub fn to_shape(&self, now: SystemTime) -> SseConnectSseRegion {
        SseConnectSseRegion {
            region_name: Some(self.name.clone()),
            peer_health_status: (now >= self.healthy_at)
                .then(|| PEER_HEALTH_HEALTHY.to_string()),
        }
    }
}

/// A stored SSE connect: the provider it peers with, the Regions it peers in, and the
/// description and tags it was created with.
///
/// One connect per SSE provider: "You can create one SSE connect for each SSE provider in
/// your account" (`smithy_query query="doc" shape="CreateSseConnect"`), which the create
/// enforces against this store, and the provider cannot be changed afterwards — "You can't
/// change the SSE provider" (`shape="UpdateSseConnect"`) — so [`Self::vendor`] is written
/// once.
///
/// Like every record of this service, `state` is not a field but a function of what is stored
/// and the clock ([`Self::state_at`]), so reading one never writes.
#[derive(Debug, Clone)]
pub struct SseConnectRecord {
    pub id: String,
    pub arn: String,
    pub description: Option<String>,
    /// The SSE provider this connect peers with, as the create named it.
    pub vendor: String,
    /// How the account subscribes to that provider: one of `SseLicenseModel`'s values,
    /// defaulting to [`SSE_LICENSE_MODEL_BRING_YOUR_OWN`]. Stored because the request
    /// supplied it; the modelled `SseConnect` has no member for it (`smithy_query
    /// shape=SseConnect`), so it is held here rather than dropped.
    pub license_model: String,
    /// The Regions this connect peers the provider in, in the order the request naming them
    /// last gave them.
    pub regions: Vec<SseRegionRecord>,
    pub created_at: SystemTime,
    /// The instant the `CREATING` -> `AVAILABLE` transition the clock owes becomes due.
    pub available_at: SystemTime,
    /// The instant the account linking with the provider completes, the OTHER transition the
    /// clock owes a new connect (see [`PARTNER_LINK_PENDING`]).
    pub linked_at: SystemTime,
    /// The instant a CHANGE to this connect was last requested — what `UpdateSseConnect`
    /// records — or `None` for one nothing has changed since it was created. The connect is
    /// `UPDATING` until a [`SETTLE_DELAY`] after it, which is the transition that change owes.
    pub changed_at: Option<SystemTime>,
    /// The `ClientToken` of the request that minted this record, kept so a retry of that
    /// request answers this record instead of minting a second connect.
    pub client_token: Option<String>,
    pub tags: Vec<Tag>,
}

impl SseConnectRecord {
    /// This connect's lifecycle state as of `now`: `UPDATING` while the change an update
    /// asked for is in flight, `CREATING` until the create settles, and `AVAILABLE` once
    /// neither is — the rule [`ContextStoreRecord::state_at`] states for the resources beside
    /// it, with the `CREATING` this shape's own enumeration carries where those carry
    /// `PENDING`.
    pub fn state_at(&self, now: SystemTime) -> &'static str {
        if self
            .changed_at
            .is_some_and(|changed| now < changed + SETTLE_DELAY)
        {
            STATE_UPDATING
        } else if now < self.available_at {
            STATE_CREATING
        } else {
            STATE_AVAILABLE
        }
    }

    /// Whether this connect is ready to use as of `now`: the one state the operations that
    /// change it or attach to it require ("The SSE connect must be in the AVAILABLE state",
    /// `smithy_query query="doc"
    /// shape="UpdateSseConnect,CreateSseConnectAttachment,CreateSseConnectTransitGatewayAttachment"`).
    pub fn is_available(&self, now: SystemTime) -> bool {
        self.state_at(now) == STATE_AVAILABLE
    }

    /// The status of the link between this connect and the account the caller holds with the
    /// provider, as of `now` (see [`PARTNER_LINK_PENDING`]).
    pub fn partner_link_status_at(&self, now: SystemTime) -> &'static str {
        if now < self.linked_at {
            PARTNER_LINK_PENDING
        } else {
            PARTNER_LINK_LINKED
        }
    }

    /// When this connect last changed, as of `now`: the create, the change an update
    /// requested, or the transition to `AVAILABLE` once that has fallen due. DERIVED from the
    /// stored instants, so a read reports a current `UpdatedAt` without writing one.
    pub fn updated_at(&self, now: SystemTime) -> SystemTime {
        match self.changed_at {
            Some(changed) => {
                let due = changed + SETTLE_DELAY;
                if now >= due {
                    due
                } else {
                    changed
                }
            }
            None if now >= self.available_at => self.available_at,
            None => self.created_at,
        }
    }

    /// The Region names this connect peers in, in stored order.
    pub fn region_names(&self) -> Vec<&str> {
        self.regions
            .iter()
            .map(|region| region.name.as_str())
            .collect()
    }

    /// Whether this connect peers the provider in `region`.
    pub fn peers_in(&self, region: &str) -> bool {
        self.regions.iter().any(|held| held.name == region)
    }

    /// Record `requested` as the Regions this connect peers in, at `now`, answering whether
    /// that CHANGED the record.
    ///
    /// A Region the connect already peers in keeps the peering it has — and so the health it
    /// already reports — while one the request adds starts its own peering, due a
    /// [`SETTLE_DELAY`] later, and one the request leaves out is dropped. A request that asks
    /// for the Regions the connect already holds, in the order it holds them, is no change, so
    /// it writes nothing and owes no transition — the rule [`write_supplied`] states for every
    /// update of this service.
    pub fn set_regions(&mut self, requested: &[String], now: SystemTime) -> bool {
        if self.region_names() == requested.iter().map(String::as_str).collect::<Vec<&str>>() {
            return false;
        }
        self.regions = requested
            .iter()
            .map(|name| SseRegionRecord {
                name: name.clone(),
                healthy_at: self
                    .regions
                    .iter()
                    .find(|held| held.name == *name)
                    .map_or(now + SETTLE_DELAY, |held| held.healthy_at),
            })
            .collect();
        true
    }

    /// Record `description` as this connect's description, at `now`, answering whether that
    /// CHANGED the record. See [`ContextStoreRecord::set_description`].
    pub fn set_description(&mut self, description: Option<String>) -> bool {
        write_supplied(&mut self.description, description.map(Some))
    }

    /// Note that this connect has CHANGED at `now`, which is what leaves it `UPDATING` until
    /// the transition the clock owes falls due ([`Self::state_at`]).
    pub fn changed_now(&mut self, now: SystemTime) {
        self.changed_at = Some(now);
    }

    /// The modelled `SseConnect` for this record as of `now`, where `attachment_regions` are
    /// the Regions it has attachments in ([`ComAmazonawsNetworkmanagerNetworkmanagerState::sse_connect_attachment_regions`]).
    pub fn to_shape(&self, attachment_regions: Vec<String>, now: SystemTime) -> SseConnect {
        self.to_shape_with_state(self.state_at(now), attachment_regions, now)
    }

    /// The modelled `SseConnect` for this record, forcing `state` — used by
    /// `DeleteSseConnect`, which reports the record it just removed as `DELETING`.
    pub fn to_shape_with_state(
        &self,
        state: &str,
        attachment_regions: Vec<String>,
        now: SystemTime,
    ) -> SseConnect {
        SseConnect {
            sse_connect_id: Some(self.id.clone()),
            sse_connect_arn: Some(self.arn.clone()),
            description: self.description.clone(),
            sse_regions: Some(
                self.regions
                    .iter()
                    .map(|region| region.to_shape(now))
                    .collect(),
            ),
            attachment_regions: Some(
                attachment_regions
                    .into_iter()
                    .map(|region_name| SseConnectAttachmentRegion {
                        region_name: Some(region_name),
                    })
                    .collect(),
            ),
            sse_vendor: Some(self.vendor.clone()),
            state: Some(state.to_string()),
            partner_link_status: Some(self.partner_link_status_at(now).to_string()),
            created_at: Some(epoch_seconds(self.created_at)),
            updated_at: Some(epoch_seconds(self.updated_at(now))),
            tags: Some(self.tags.clone()),
        }
    }
}

/// A stored attachment between an SSE connect and a TRANSIT GATEWAY.
///
/// The attachment "is in the Region of the transit gateway, which doesn't need to be one of
/// the Regions of the SSE connect", and "if another account owns the transit gateway, the
/// attachment is in the PENDING_ATTACHMENT_ACCEPTANCE state until the transit gateway owner
/// accepts it" (`smithy_query query="doc"
/// shape="CreateSseConnectTransitGatewayAttachment"`). That acceptance is the gateway owner's
/// to give through the service that owns the gateway, and no operation of this service grants
/// it, so an attachment waiting for one waits ([`Self::available_at`]) exactly as a core
/// network attachment waits for the acceptance its policy asked for.
#[derive(Debug, Clone)]
pub struct SseConnectTransitGatewayAttachmentRecord {
    pub id: String,
    pub arn: String,
    /// The SSE connect this attachment belongs to.
    pub sse_connect_id: String,
    /// The ARN of the transit gateway attached, as the request named it.
    pub transit_gateway_arn: String,
    /// The id of the attachment the attached gateway holds: "Use this ID to accept or reject
    /// the attachment and to configure transit gateway route table association and
    /// propagation" (`smithy_query query="doc" shape="SseConnectTransitGatewayAttachment"
    /// member="TransitGatewayAttachmentId"`). A resource of the gateway rather than a request
    /// member, so it is minted with the attachment under the prefix
    /// [`TRANSIT_GATEWAY_PEERING_ATTACHMENT_KIND`] names.
    pub transit_gateway_attachment_id: String,
    /// The Region the attached gateway is in, which is the Region this attachment is in —
    /// read from the gateway's own ARN ([`ec2_resource_region`]) rather than from a request
    /// member, and what the connect reports as one of its attachment Regions.
    pub region: String,
    pub created_at: SystemTime,
    /// The instant the `CREATING` -> `AVAILABLE` transition the clock owes becomes due, or
    /// `None` while the attachment is still waiting for the acceptance of the account that
    /// owns the gateway: nothing is being created until that acceptance is given, so no
    /// transition is owed on it until then.
    pub available_at: Option<SystemTime>,
    /// The `ClientToken` of the request that minted this record, kept so a retry of that
    /// request answers this record instead of minting a second attachment.
    pub client_token: Option<String>,
    pub tags: Vec<Tag>,
}

impl SseConnectTransitGatewayAttachmentRecord {
    /// This attachment's state as of `now`: `PENDING_ATTACHMENT_ACCEPTANCE` while it waits
    /// for the gateway owner's acceptance, `CREATING` until the transition the clock owes
    /// falls due, and `AVAILABLE` after it.
    pub fn state_at(&self, now: SystemTime) -> &'static str {
        match self.available_at {
            None => STATE_PENDING_ATTACHMENT_ACCEPTANCE,
            Some(available_at) if now < available_at => STATE_CREATING,
            Some(_) => STATE_AVAILABLE,
        }
    }

    /// Whether this attachment carries traffic as of `now`, which is what puts the network it
    /// attaches among the destinations of the connect's routes
    /// ([`ComAmazonawsNetworkmanagerNetworkmanagerState::sse_connect_routes`]).
    pub fn is_available(&self, now: SystemTime) -> bool {
        self.state_at(now) == STATE_AVAILABLE
    }

    /// When this attachment last changed, as of `now`: the create, or the transition to
    /// `AVAILABLE` once that has fallen due. DERIVED, like [`SseConnectRecord::updated_at`].
    pub fn updated_at(&self, now: SystemTime) -> SystemTime {
        match self.available_at {
            Some(available_at) if now >= available_at => available_at,
            _ => self.created_at,
        }
    }

    /// The modelled `SseConnectTransitGatewayAttachment` for this record as of `now`.
    pub fn to_shape(&self, now: SystemTime) -> SseConnectTransitGatewayAttachment {
        self.to_shape_with_state(self.state_at(now), now)
    }

    /// The modelled shape for this record, forcing `state` — used by the delete, which
    /// reports the record it just removed as `DELETING`.
    pub fn to_shape_with_state(
        &self,
        state: &str,
        now: SystemTime,
    ) -> SseConnectTransitGatewayAttachment {
        SseConnectTransitGatewayAttachment {
            sse_connect_transit_gateway_attachment_id: Some(self.id.clone()),
            sse_connect_transit_gateway_attachment_arn: Some(self.arn.clone()),
            sse_connect_id: Some(self.sse_connect_id.clone()),
            // The attachment is created by the account this emulator presents, which is
            // therefore the account that owns it — whoever owns the gateway it attaches.
            owner_account_id: Some(::engine::emulator_account_id().to_string()),
            transit_gateway_arn: Some(self.transit_gateway_arn.clone()),
            transit_gateway_attachment_id: Some(self.transit_gateway_attachment_id.clone()),
            state: Some(state.to_string()),
            // "The reason for the current state of the attachment, if available"
            // (`smithy_query shape=SseConnectTransitGatewayAttachment`), and the one reason
            // code the model declares is `TRANSIT_GATEWAY_OWNER_REJECTED` (`smithy_query
            // shape=SseConnectTransitGatewayAttachmentStateReasonCode`): nothing of this
            // service rejects an attachment on the gateway owner's behalf, so no attachment
            // here is in a state that has a reason to report.
            state_reason: None,
            created_at: Some(epoch_seconds(self.created_at)),
            updated_at: Some(epoch_seconds(self.updated_at(now))),
            tags: Some(self.tags.clone()),
        }
    }
}

impl ComAmazonawsNetworkmanagerNetworkmanagerState {
    /// The SSE connect the ARN `arn` names, or `None` when this service holds no connect
    /// under it.
    ///
    /// The record's own ARN is re-checked against `arn`, so an ARN carrying a stored id under
    /// another account or partition names no connect — the rule
    /// [`Self::tags_of`] applies to every ARN this service resolves.
    pub fn sse_connect_by_arn(&self, arn: &str) -> Option<&SseConnectRecord> {
        let parts = parse_resource_arn(arn)?;
        if parts.kind != SSE_CONNECT_KIND {
            return None;
        }
        self.sse_connects
            .get(parts.id)
            .filter(|record| record.arn == arn)
    }

    /// The SSE connect that already peers with the provider `vendor`, or `None` when none
    /// does: "You can create one SSE connect for each SSE provider in your account"
    /// (`smithy_query query="doc" shape="CreateSseConnect"`), which is what a create checks
    /// before it stores anything.
    pub fn sse_connect_of_vendor(&self, vendor: &str) -> Option<&SseConnectRecord> {
        self.sse_connects
            .values()
            .find(|record| record.vendor == vendor)
    }

    /// The core network attachments of the SSE connect whose ARN is `sse_connect_arn`, in
    /// `AttachmentId` order.
    ///
    /// An SSE connect is attached to a core network by an ordinary attachment of that core
    /// network whose attached resource IS the connect ([`AttachmentDetail::SseConnect`]), so
    /// the one attachment store serves this and `ListAttachments` alike.
    pub fn sse_connect_core_network_attachments<'state>(
        &'state self,
        sse_connect_arn: &'state str,
    ) -> impl Iterator<Item = &'state AttachmentRecord> {
        self.attachments.values().filter(move |record| {
            matches!(record.detail, AttachmentDetail::SseConnect)
                && record.resource_arn == sse_connect_arn
        })
    }

    /// The transit gateway attachments of the SSE connect `sse_connect_id`, in
    /// `SseConnectTransitGatewayAttachmentId` order.
    pub fn sse_connect_transit_gateway_attachments_of<'state>(
        &'state self,
        sse_connect_id: &'state str,
    ) -> impl Iterator<Item = &'state SseConnectTransitGatewayAttachmentRecord> {
        self.sse_connect_transit_gateway_attachments
            .values()
            .filter(move |record| record.sse_connect_id == sse_connect_id)
    }

    /// The Regions the SSE connect `sse_connect_id` has attachments in, in Region order and
    /// each once — the `SseConnect$AttachmentRegions` a read of the connect reports.
    ///
    /// Only a TRANSIT GATEWAY attachment names a Region: it is in the Region of the gateway it
    /// attaches, while "a core network uses a single attachment to an SSE connect for all
    /// Regions" (`smithy_query query="doc" shape="CreateSseConnectAttachment"`) and so names
    /// none. DERIVED from the stored attachments, so creating or deleting one changes what the
    /// connect reports without anything being written onto the connect.
    pub fn sse_connect_attachment_regions(&self, sse_connect_id: &str) -> Vec<String> {
        let regions: BTreeSet<&str> = self
            .sse_connect_transit_gateway_attachments_of(sse_connect_id)
            .map(|record| record.region.as_str())
            .collect();
        regions.into_iter().map(str::to_string).collect()
    }

    /// The modelled `SseConnect` the stored connect `sse_connect_id` reports as of `now`, or
    /// `None` when this service holds no such connect.
    ///
    /// The one rendering every reader of a connect goes through, so the create, the read, the
    /// listing and the update cannot report a connect differently.
    pub fn sse_connect_shape(&self, sse_connect_id: &str, now: SystemTime) -> Option<SseConnect> {
        let record = self.sse_connects.get(sse_connect_id)?;
        Some(record.to_shape(self.sse_connect_attachment_regions(sse_connect_id), now))
    }

    /// How many attachments of either kind the SSE connect `sse_connect_id` still holds,
    /// paired with the kind each count is of, in the order a refusal should list them — what
    /// [`dependents_block_delete`] turns into the dependency `ValidationException` of
    /// `DeleteSseConnect`: "You must delete all attachments of the SSE connect before you
    /// delete it" (`smithy_query query="doc" shape="DeleteSseConnect"`).
    pub fn sse_connect_dependents(&self, sse_connect_id: &str) -> Vec<(&'static str, usize)> {
        let arn = self
            .sse_connects
            .get(sse_connect_id)
            .map(|record| record.arn.clone())
            .unwrap_or_default();
        vec![
            (
                ATTACHMENT_KIND,
                self.sse_connect_core_network_attachments(&arn).count(),
            ),
            (
                SSE_CONNECT_TRANSIT_GATEWAY_ATTACHMENT_KIND,
                self.sse_connect_transit_gateway_attachments_of(sse_connect_id)
                    .count(),
            ),
        ]
    }

    /// Whether the SSE connect `sse_connect_id` serves the Region `region` at all: "the Region
    /// must be one of the Regions of the SSE connect or a Region where the SSE connect has an
    /// attachment" (`smithy_query query="doc" shape="GetSseConnectRoutesRequest"
    /// member="RegionName"`), which is what a read of its routes is judged against.
    pub fn sse_connect_serves_region(&self, sse_connect_id: &str, region: &str) -> bool {
        self.sse_connects
            .get(sse_connect_id)
            .is_some_and(|connect| connect.peers_in(region))
            || self
                .sse_connect_transit_gateway_attachments_of(sse_connect_id)
                .any(|record| record.region == region)
    }

    /// The routes the SSE connect `sse_connect_id` holds in `region` as of `now`, each keyed
    /// by its source and its prefix so the listing has one stable order and a page token can
    /// name a key offset into it.
    ///
    /// A connect's route table in a Region is a function of the connect and its attachments:
    ///
    /// * what the attached networks send OUT ([`SSE_ROUTE_SOURCE_ATTACHED_NETWORK`]) goes to
    ///   the SSE provider, as the DEFAULT route of each address family — "a default route that
    ///   sends traffic from your network to the SSE provider" ([`SSE_ROUTE_TYPE_DEFAULT`]). Its
    ///   destination is the provider in THIS Region where the connect's peering here is up,
    ///   and otherwise the provider in each Region whose peering is — the Regions this connect
    ///   reaches the provider through, which is what gives a Region that only holds an
    ///   attachment a route out;
    /// * what the connect receives FROM the provider ([`SSE_ROUTE_SOURCE_SSE`]) goes to the
    ///   networks attached in this Region, so each such route carries one destination per
    ///   attachment carrying traffic there — the transit gateway attachments in the Region and
    ///   the core network attachment, which serves every Region of the connect.
    ///
    /// Each route exists only where it has somewhere to lead: a connect whose peerings are all
    /// still coming up ([`SseRegionRecord::healthy_at`]) holds no route out, and one with
    /// nothing attached in the Region holds no route in, rather than a route reaching nothing.
    /// Nothing is written: a read of a route table leaves the store exactly as the next caller
    /// would have found it.
    pub fn sse_connect_routes(
        &self,
        sse_connect_id: &str,
        region: &str,
        now: SystemTime,
    ) -> Vec<(String, SseConnectRoute)> {
        let Some(connect) = self.sse_connects.get(sse_connect_id) else {
            return Vec::new();
        };
        let up: Vec<&str> = connect
            .regions
            .iter()
            .filter(|held| now >= held.healthy_at)
            .map(|held| held.name.as_str())
            .collect();
        let reached: Vec<&str> = if up.contains(&region) {
            vec![region]
        } else {
            up
        };
        let to_provider: Vec<SseConnectRouteDestination> = reached
            .into_iter()
            .map(|sse_region| SseConnectRouteDestination {
                sse_destination: Some(SseRouteSseDestination {
                    sse_region: Some(sse_region.to_string()),
                    sse_vendor: Some(connect.vendor.clone()),
                    sse_route_type: Some(SSE_ROUTE_TYPE_DEFAULT.to_string()),
                }),
                transit_gateway_destination: None,
                core_network_destination: None,
            })
            .collect();

        let mut to_networks: Vec<SseConnectRouteDestination> = self
            .sse_connect_transit_gateway_attachments_of(sse_connect_id)
            .filter(|record| record.region == region && record.is_available(now))
            .map(|record| SseConnectRouteDestination {
                sse_destination: None,
                transit_gateway_destination: Some(SseRouteTransitGatewayDestination {
                    sse_connect_transit_gateway_attachment_id: Some(record.id.clone()),
                }),
                core_network_destination: None,
            })
            .collect();
        to_networks.extend(
            self.sse_connect_core_network_attachments(&connect.arn)
                .filter(|record| record.state_at(now) == STATE_AVAILABLE)
                .map(|record| SseConnectRouteDestination {
                    sse_destination: None,
                    transit_gateway_destination: None,
                    core_network_destination: Some(SseRouteCoreNetworkDestination {
                        sse_connect_core_network_attachment_id: Some(record.id.clone()),
                    }),
                }),
        );

        let mut routes: Vec<(String, SseConnectRoute)> = Vec::new();
        for block in DEFAULT_ROUTE_BLOCKS {
            if !to_provider.is_empty() {
                routes.push((
                    sse_route_key(SSE_ROUTE_SOURCE_ATTACHED_NETWORK, block),
                    SseConnectRoute {
                        destination_cidr_block: Some(block.to_string()),
                        destinations: Some(to_provider.clone()),
                        source: Some(SSE_ROUTE_SOURCE_ATTACHED_NETWORK.to_string()),
                    },
                ));
            }
            if !to_networks.is_empty() {
                routes.push((
                    sse_route_key(SSE_ROUTE_SOURCE_SSE, block),
                    SseConnectRoute {
                        destination_cidr_block: Some(block.to_string()),
                        destinations: Some(to_networks.clone()),
                        source: Some(SSE_ROUTE_SOURCE_SSE.to_string()),
                    },
                ));
            }
        }
        routes.sort_by(|(left, _), (right, _)| left.cmp(right));
        routes
    }
}

/// The key one SSE connect route is paged under: the source of the traffic it applies to,
/// then the prefix it carries.
///
/// A route table holds one route per source and prefix, and the two coordinates together are
/// unique, so the listing is ordered by source and then by prefix and a page token (which
/// names a key offset, see [`paginate`]) can resume inside it.
pub fn sse_route_key(source: &str, destination_cidr_block: &str) -> String {
    format!("{source}/{destination_cidr_block}")
}
