// SPDX-License-Identifier: CC0-1.0

//! The Amazon Web Services locations this service can host game servers in — the
//! managed-location catalog `ListLocations` reports under the `AWS` filter, and the UDP
//! ping beacon each of them carries.
//!
//! A managed location is not a resource a caller creates (those are the custom locations
//! `CreateLocation` persists, which `super::CustomLocationRecord` holds): it is reference
//! data, the set of Amazon Web Services Regions and Local Zones the service offers. So it
//! lives here as a table rather than in the store, and `super` re-exports every item, so a
//! caller names `crate::state::MANAGED_LOCATIONS` as it does the rest of the state API.
//!
//! The beacon a location reports is the address a game client DIALS to measure its players'
//! latency to that hosting location. For a location THIS deployment hosts — one of the
//! Region a request is served in — that is the address this emulator is reached at, since a
//! host in the service's own zone resolves to nothing here ([`HostedBeacons`]); for any other
//! location it is the host the service publishes for it, which is reference data about a
//! hosting location this deployment does not operate. Nothing here resolves, dials or listens
//! on either: the value is formatted into the `ListLocations` response body and read by
//! nothing else in this crate, and the emulator opens no socket and makes no outbound
//! connection for it.

use crate::ops::types::{LocationModel, PingBeacon, UDPEndpoint};

/// The port a managed location's ping beacon answers on: `UDPEndpoint$Port`'s own doc —
/// "For Amazon GameLift Servers ping beacons, this is typically port 7770"
/// (`smithy_query(query="doc",shape="UDPEndpoint",member="Port")`).
pub const PING_BEACON_PORT: i32 = 7770;

/// The host-name prefix every managed location's ping beacon carries, in the service's own
/// `api.aws` zone: `gamelift-ping.<region>.api.aws` for a Region and
/// `gamelift-ping-<city code>.<parent region>.api.aws` for a Local Zone, where the city
/// code is the city/airport code of the zone — the part of the location's name that
/// follows its parent Region, without the trailing numeric index that distinguishes the
/// zones of one city, so those zones share the city's one beacon.
const PING_BEACON_PREFIX: &str = "gamelift-ping";

/// The DNS zone the beacons are published in.
const PING_BEACON_SUFFIX: &str = "api.aws";

/// Every Amazon Web Services location this service hosts game servers in, as
/// `(location name, the Region the location sits in)` — equal for a Region itself, the
/// parent Region for a Local Zone.
///
/// `LocationStringModel` types a location name as a plain string (len 1..64, pattern
/// `^[A-Za-z0-9\-]+$`), so the value set is not in the model: it is the published Amazon
/// GameLift Servers service-location list (the "Service locations" reference
/// `ListLocations`' own doc links to, which names the Regions and the Local Zones the
/// service offers) — the Regions the service offers for managed hosting and the Local
/// Zones of those Regions, and only those: a Region or zone the service does not offer is
/// not a location a caller may deploy a fleet to, so reporting one would tell a client a
/// `CreateFleet` is legal when it is not.
///
/// Listed Region by Region, each Region followed by its Local Zones and the Regions in
/// name order, so one reader can see at a glance which locations belong together — and so
/// the list a paginated walk pages over is stable.
pub const MANAGED_LOCATIONS: &[(&str, &str)] = &[
    ("af-south-1", "af-south-1"),
    ("af-south-1-los-1", "af-south-1"),
    ("ap-east-1", "ap-east-1"),
    ("ap-northeast-1", "ap-northeast-1"),
    ("ap-northeast-2", "ap-northeast-2"),
    ("ap-northeast-3", "ap-northeast-3"),
    ("ap-south-1", "ap-south-1"),
    ("ap-south-2", "ap-south-2"),
    ("ap-southeast-1", "ap-southeast-1"),
    ("ap-southeast-2", "ap-southeast-2"),
    ("ap-southeast-3", "ap-southeast-3"),
    ("ap-southeast-5", "ap-southeast-5"),
    ("ap-southeast-7", "ap-southeast-7"),
    ("ca-central-1", "ca-central-1"),
    ("eu-central-1", "eu-central-1"),
    ("eu-north-1", "eu-north-1"),
    ("eu-south-1", "eu-south-1"),
    ("eu-south-2", "eu-south-2"),
    ("eu-west-1", "eu-west-1"),
    ("eu-west-2", "eu-west-2"),
    ("eu-west-3", "eu-west-3"),
    ("il-central-1", "il-central-1"),
    ("me-south-1", "me-south-1"),
    ("mx-central-1", "mx-central-1"),
    ("sa-east-1", "sa-east-1"),
    ("us-east-1", "us-east-1"),
    ("us-east-1-atl-1", "us-east-1"),
    ("us-east-1-atl-2", "us-east-1"),
    ("us-east-1-bue-1", "us-east-1"),
    ("us-east-1-chi-1", "us-east-1"),
    ("us-east-1-chi-2", "us-east-1"),
    ("us-east-1-dfw-1", "us-east-1"),
    ("us-east-1-dfw-2", "us-east-1"),
    ("us-east-1-iah-1", "us-east-1"),
    ("us-east-1-iah-2", "us-east-1"),
    ("us-east-1-lim-1", "us-east-1"),
    ("us-east-1-mci-1", "us-east-1"),
    ("us-east-1-mia-2", "us-east-1"),
    ("us-east-1-nyc-2", "us-east-1"),
    ("us-east-2", "us-east-2"),
    ("us-west-1", "us-west-1"),
    ("us-west-2", "us-west-2"),
    ("us-west-2-den-1", "us-west-2"),
    ("us-west-2-lax-1", "us-west-2"),
    ("us-west-2-phx-1", "us-west-2"),
    ("us-west-2-phx-2", "us-west-2"),
];

/// Whether `location` is one of the locations this service publishes — a Region it offers or
/// a Local Zone of such a Region — rather than a location this store merely knows about
/// because a request was signed for it or a stored fleet deploys to it.
pub fn is_managed_location(location: &str) -> bool {
    MANAGED_LOCATIONS.iter().any(|(name, _)| *name == location)
}

/// The Region `location` sits in: the location itself when it names a Region, its parent
/// Region when it names a Local Zone of one, and — for a location this table does not
/// carry, such as a Region a request was signed for or one a stored fleet deploys to — the
/// location itself, since nothing names it as a zone of anywhere else.
pub fn parent_region(location: &str) -> &str {
    MANAGED_LOCATIONS
        .iter()
        .find(|(name, _)| *name == location)
        .map_or_else(
            || {
                MANAGED_LOCATIONS
                    .iter()
                    .filter(|(name, region)| name == region)
                    .map(|(_, region)| *region)
                    .filter(|region| {
                        location
                            .strip_prefix(region)
                            .is_some_and(|rest| rest.starts_with('-'))
                    })
                    // The longest matching Region wins, so a zone of a Region whose name
                    // another Region's name is a prefix of is attributed to the right one.
                    .max_by_key(|region| region.len())
                    .unwrap_or(location)
            },
            |(_, region)| *region,
        )
}

/// The ping-beacon host name the SERVICE publishes for `location`.
///
/// `PingBeacon` is "information about the UDP ping beacon for this location. Ping beacons
/// are fixed endpoints that you can use to measure network latency between a player device
/// and an Amazon GameLift Servers hosting location" — a fixed address of the hosting
/// location itself, published per Region and per Local Zone, so it is derived from the
/// location's name rather than stored.
///
/// This is the address of a location in the service's own set of hosting Regions, which is
/// what a caller is told about a location THIS deployment does not host
/// ([`HostedBeacons::beacon_domain`]).
pub fn published_ping_beacon_domain(location: &str) -> String {
    let region = parent_region(location);
    match location
        .strip_prefix(region)
        .and_then(|rest| rest.strip_prefix('-'))
    {
        Some(zone) if !zone.is_empty() => {
            let city = local_zone_city_code(zone);
            format!("{PING_BEACON_PREFIX}-{city}.{region}.{PING_BEACON_SUFFIX}")
        }
        _ => format!("{PING_BEACON_PREFIX}.{region}.{PING_BEACON_SUFFIX}"),
    }
}

/// The city/airport code of a Local Zone, given the part of its name that follows its
/// parent Region: `zone` without the trailing numeric index.
///
/// A Local Zone's name is `<parent region>-<city code>-<index>`, the index distinguishing
/// the zones a city holds. The beacon is published per hosting CITY, so the zones of one
/// city share one host name and the index is not part of it. A remainder that carries no
/// trailing numeric segment is a city code already and is used whole.
fn local_zone_city_code(zone: &str) -> &str {
    zone.rsplit_once('-')
        .filter(|(city, index)| {
            !city.is_empty() && !index.is_empty() && index.bytes().all(|byte| byte.is_ascii_digit())
        })
        .map_or(zone, |(city, _)| city)
}

/// WHERE a player device reaches the ping beacon of each managed location, for one request.
///
/// A beacon is an address a client DIALS — "fixed endpoints that you can use to measure
/// network latency between a player device and an Amazon GameLift Servers hosting location"
/// — so it has to be an address that answers where that client runs. The locations of the
/// Region a request is served in are the ones hosted by THIS deployment, and a host in the
/// service's own `api.aws` zone resolves to nothing on the machine this emulator runs on: a
/// client probing such a name measures the latency to nothing, or leaves this deployment for
/// public Amazon Web Services. So the beacon of a location this emulator hosts names the
/// address this emulator is REACHED at, the way every other address this service publishes
/// for a client to dial does ([`super::service_sdk_endpoint`]), and the beacon of a location
/// it does not host stays the host the service publishes for THAT location
/// ([`published_ping_beacon_domain`]) — reference data about a hosting location that is not
/// this one, which no client of this deployment is served by.
///
/// WHICH address is this emulator's own is the tree's one reading of that question
/// (`service_common::data_plane_addressing::reached_emulator_host_and_port`), so this service
/// writes no second rule for it. The PORT published beside the host stays the beacon port the
/// service documents ([`PING_BEACON_PORT`]): a latency probe is a datagram, the core opens no
/// datagram socket for a service to answer on, so there is no port of this process to name
/// there — the member carries the service's documented beacon port, and the host carries
/// where this deployment is.
///
/// What the value is, then, is an ADDRESSING claim and nothing more, as the endpoints a
/// registered compute carries are: no datagram listener of this process answers a probe sent
/// to it, because there is none to open. What it does say is where this deployment is, rather
/// than where the real service is — which is what the member is for, and what a name in the
/// service's own zone cannot say here.
#[derive(Debug, Clone)]
pub struct HostedBeacons {
    /// The Region the request this was read from is served in — whose locations are the ones
    /// this emulator hosts game servers in.
    served_region: String,
    /// The host this emulator is reached at, or `None` for a deployment served at no address
    /// at all (an in-process call with no socket behind it), which has no address of its own
    /// to publish.
    reached_host: Option<String>,
}

impl HostedBeacons {
    /// Read off the request: the Region it is served in and the address it reached this
    /// emulator at.
    pub fn of_request(ctx: &::smithy_server_runtime::OperationContext<'_>) -> Self {
        Self {
            served_region: super::request_region(ctx),
            reached_host: ::service_common::data_plane_addressing::reached_emulator_host_and_port(
                ctx.parts(),
                ctx.endpoint().as_str(),
            )
            .map(|(host, _port)| host),
        }
    }

    /// Whether this deployment is the one hosting `location`: a location of the Region this
    /// request is served in, the Region itself or one of its Local Zones.
    fn hosts(&self, location: &str) -> bool {
        parent_region(location) == self.served_region
    }

    /// The host `location`'s ping beacon answers a player device's latency probes on: this
    /// emulator's own address for a location it hosts, the host the service publishes for
    /// the location otherwise.
    pub fn beacon_domain(&self, location: &str) -> String {
        match &self.reached_host {
            Some(host) if self.hosts(location) => host.clone(),
            _ => published_ping_beacon_domain(location),
        }
    }

    /// The `PingBeacon` a managed location carries.
    pub fn beacon(&self, location: &str) -> PingBeacon {
        PingBeacon {
            udp_endpoint: Some(UDPEndpoint {
                domain: Some(self.beacon_domain(location)),
                port: Some(PING_BEACON_PORT),
            }),
        }
    }

    /// An Amazon Web Services location as `ListLocations` reports it: its name and, for a
    /// location this service publishes, the ping beacon a player device reaches it at — and
    /// no ARN, since an ARN "is assigned to a custom location resource", which this is not.
    ///
    /// A location the published table does not carry is reported without a beacon: the
    /// service publishes one only for the locations it operates, so naming an address for a
    /// location it does not would be an endpoint nothing answers on.
    pub fn location_model(&self, location: &str) -> LocationModel {
        LocationModel {
            location_name: Some(location.to_string()),
            location_arn: None,
            ping_beacon: is_managed_location(location).then(|| self.beacon(location)),
        }
    }
}
