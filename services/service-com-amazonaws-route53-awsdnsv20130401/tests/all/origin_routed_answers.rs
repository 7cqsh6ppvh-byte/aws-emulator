// SPDX-License-Identifier: CC0-1.0

//! What a zone's own name servers answer a query by the ORIGIN of that query: the geolocation
//! group selected by the client subnet the asking resolver stated, and the geoproximity group
//! selected by how far each member's place is from the querier.
//!
//! RULE: a query carried to a name server of a public hosted zone is placed by what it says about
//! where it came from — the EDNS(0) client subnet the resolver passed on (RFC 7871), and the
//! Region the client that carried it sits in — and a routing group at the queried name is
//! answered from that placement: a geolocation group answers from the member whose location
//! covers the client subnet most specifically, from its `*` member when none covers it, and with
//! NODATA plus the zone's own `SOA` when it holds no such member; a geoproximity group answers
//! from the member whose place is nearest the querier, bias applied.
//!
//! The rows span what the rule generalises over: the granularity of a geolocation member (a
//! country, a continent, the `*` default), the country a client subnet places in, a subnet no
//! address block places at all, an IPv6 client subnet, a query carrying no client subnet, the
//! three forms a geoproximity location takes (a Region, a Local Zone group, coordinates of its
//! own), the Region the querier sits in, a bias that expands a far location past a near one, and
//! a querier no place is known for.
//!
//! Nothing here is canned: both answers are read off the record sets `ChangeResourceRecordSets`
//! wrote, through the same name servers `CreateHostedZone` published.

use std::sync::Arc;

use service_common::authoritative_dns::{AuthoritativeDnsPlane, Querier, DNS_PORT};
use simple_dns::rdata::RData;
use simple_dns::{Name, Packet, PacketFlag, Question, QCLASS, QTYPE, RCODE};
use smithy_server_runtime::MultiServiceRouter;

use crate::hosted_zone_records::{call, change_batch_body, create_zone_body, Reply};

/// The zone every row below asks inside.
const ZONE: &str = "routed.example.com";

/// The id of every query this suite frames, which one exchange is built and read back before the
/// next is framed.
const QUERY_ID: u16 = 0x5a3c;

/// The type code of an `OPT` pseudo-record, the EDNS(0) record a resolver carries its options in
/// (RFC 6891 § 6.1.1).
const OPT_TYPE_CODE: u16 = 41;

/// The UDP payload size the queries below advertise, which stands where an OPT record's class
/// would (RFC 6891 § 6.1.3).
const CLIENT_UDP_PAYLOAD: u16 = 1232;

/// The EDNS(0) option code of the client subnet a resolver states a query on behalf of
/// (RFC 7871 § 6).
const CLIENT_SUBNET_OPTION_CODE: u16 = 8;

/// The `FAMILY` of an IPv4 and of an IPv6 client subnet (RFC 7871 § 6).
const FAMILY_IPV4: u16 = 1;
/// See [`FAMILY_IPV4`].
const FAMILY_IPV6: u16 = 2;

/// The type code of a `SOA` record (RFC 1035 § 3.2.2), which is the record a negative answer
/// carries in its authority section.
const SOA_TYPE_CODE: u16 = 6;

/// One record set of a routing group, as a change batch states it: the name, the identifier that
/// tells it from its siblings, the routing element itself and the address it answers with.
struct Sibling {
    /// The name the group stands at, inside [`ZONE`].
    name: &'static str,
    /// `SetIdentifier`, unique among the group's members.
    identifier: &'static str,
    /// The routing element, already rendered (`<GeoLocation>`, `<GeoProximityLocation>`).
    routing: &'static str,
    /// The one address the member answers with.
    address: &'static str,
}

/// The geolocation group with NO `*` default, the geolocation group that has one, and the
/// geoproximity groups: every record set this suite publishes.
const PUBLISHED: &[Sibling] = &[
    // A geolocation group naming a country, the continent that country is in, and another
    // country — and no `*` default, so a query from anywhere else is answered with no record.
    Sibling {
        name: "edge.routed.example.com",
        identifier: "netherlands",
        routing: "<GeoLocation><CountryCode>NL</CountryCode></GeoLocation>",
        address: "192.0.2.11",
    },
    Sibling {
        name: "edge.routed.example.com",
        identifier: "europe",
        routing: "<GeoLocation><ContinentCode>EU</ContinentCode></GeoLocation>",
        address: "192.0.2.12",
    },
    Sibling {
        name: "edge.routed.example.com",
        identifier: "japan",
        routing: "<GeoLocation><CountryCode>JP</CountryCode></GeoLocation>",
        address: "192.0.2.13",
    },
    Sibling {
        name: "edge.routed.example.com",
        identifier: "oceania",
        routing: "<GeoLocation><ContinentCode>OC</ContinentCode></GeoLocation>",
        address: "192.0.2.14",
    },
    // The same group WITH the default member, which answers every query the other member's
    // location does not cover.
    Sibling {
        name: "any.routed.example.com",
        identifier: "netherlands",
        routing: "<GeoLocation><CountryCode>NL</CountryCode></GeoLocation>",
        address: "192.0.2.21",
    },
    Sibling {
        name: "any.routed.example.com",
        identifier: "everywhere-else",
        routing: "<GeoLocation><CountryCode>*</CountryCode></GeoLocation>",
        address: "192.0.2.22",
    },
    // A geoproximity group of two Regions far apart on the globe.
    Sibling {
        name: "plain.routed.example.com",
        identifier: "far",
        routing: "<GeoProximityLocation><AWSRegion>ap-southeast-2</AWSRegion>\
                  </GeoProximityLocation>",
        address: "192.0.2.30",
    },
    Sibling {
        name: "plain.routed.example.com",
        identifier: "near",
        routing: "<GeoProximityLocation><AWSRegion>us-west-2</AWSRegion></GeoProximityLocation>",
        address: "192.0.2.31",
    },
    // A geoproximity group whose members state their places the other two ways: coordinates of
    // their own, and a Local Zone group.
    Sibling {
        name: "coords.routed.example.com",
        identifier: "amsterdam",
        routing: "<GeoProximityLocation><Coordinates><Latitude>52.37</Latitude>\
                  <Longitude>4.90</Longitude></Coordinates></GeoProximityLocation>",
        address: "192.0.2.40",
    },
    Sibling {
        name: "coords.routed.example.com",
        identifier: "oregon",
        routing: "<GeoProximityLocation><AWSRegion>us-west-2</AWSRegion></GeoProximityLocation>",
        address: "192.0.2.41",
    },
    Sibling {
        name: "zonegroup.routed.example.com",
        identifier: "denver",
        routing: "<GeoProximityLocation><LocalZoneGroup>us-west-2-den-1</LocalZoneGroup>\
                  </GeoProximityLocation>",
        address: "192.0.2.50",
    },
    Sibling {
        name: "zonegroup.routed.example.com",
        identifier: "frankfurt",
        routing: "<GeoProximityLocation><AWSRegion>eu-central-1</AWSRegion>\
                  </GeoProximityLocation>",
        address: "192.0.2.51",
    },
    // The same two Regions, with the far one's region widely EXPANDED by its bias and the near
    // one's SHRUNK by its own — which together carry the far one past it.
    Sibling {
        name: "biased.routed.example.com",
        identifier: "near",
        routing: "<GeoProximityLocation><AWSRegion>us-west-2</AWSRegion><Bias>-99</Bias>\
                  </GeoProximityLocation>",
        address: "192.0.2.60",
    },
    Sibling {
        name: "biased.routed.example.com",
        identifier: "stretched",
        routing: "<GeoProximityLocation><AWSRegion>eu-central-1</AWSRegion><Bias>99</Bias>\
                  </GeoProximityLocation>",
        address: "192.0.2.61",
    },
    // The near Region expanded, the far one left as it is: an expansion that reaches the
    // querier is what carries a location past a nearer one.
    Sibling {
        name: "stretched.routed.example.com",
        identifier: "frankfurt",
        routing: "<GeoProximityLocation><AWSRegion>eu-central-1</AWSRegion>\
                  </GeoProximityLocation>",
        address: "192.0.2.70",
    },
    Sibling {
        name: "stretched.routed.example.com",
        identifier: "ohio",
        routing: "<GeoProximityLocation><AWSRegion>us-east-2</AWSRegion><Bias>99</Bias>\
                  </GeoProximityLocation>",
        address: "192.0.2.71",
    },
];

/// The TTL every record set this suite publishes is held for.
const PUBLISHED_TTL: i64 = 60;

/// A router with just this service mounted, beside the engine it was mounted on — which is where
/// the register of the name servers it answers for lives.
fn served() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(
        service_com_amazonaws_route53_awsdnsv20130401::EmulatedService::new(Arc::clone(&engine)),
    );
    (router, engine)
}

/// The register the service recorded its authoritative DNS in when it was mounted.
fn name_servers(engine: &Arc<engine::InMemoryEngine>) -> AuthoritativeDnsPlane {
    AuthoritativeDnsPlane::of(&**engine).expect("the engine vends the register")
}

/// Create [`ZONE`], publish [`PUBLISHED`] into it, and answer the hosts it was delegated to
/// beside the engine the register lives on.
async fn published_zone() -> (Arc<engine::InMemoryEngine>, Vec<String>) {
    let (router, engine) = served();
    let reply: Reply = call(
        &router,
        "POST",
        "/2013-04-01/hostedzone",
        &create_zone_body(ZONE, "origin-routed-answers", ""),
    )
    .await;
    assert_eq!(
        reply.status, 201,
        "creating {ZONE}: expected 201, got {} with body {}",
        reply.status, reply.body
    );
    let zone_id = reply
        .first("HostedZone/Id")
        .unwrap_or_else(|| panic!("the create must answer the zone's Id; body {}", reply.body))
        .trim_start_matches("/hostedzone/")
        .to_string();
    let hosts: Vec<String> = reply
        .all("DelegationSet/NameServers/NameServer")
        .into_iter()
        .map(str::to_string)
        .collect();
    assert!(
        !hosts.is_empty(),
        "the create must publish the zone's name servers; body {}",
        reply.body
    );
    let changes: String = PUBLISHED
        .iter()
        .map(|sibling| {
            format!(
                "<Change><Action>CREATE</Action><ResourceRecordSet><Name>{}</Name><Type>A</Type>\
                 <SetIdentifier>{}</SetIdentifier>{}<TTL>{PUBLISHED_TTL}</TTL><ResourceRecords>\
                 <ResourceRecord><Value>{}</Value></ResourceRecord></ResourceRecords>\
                 </ResourceRecordSet></Change>",
                sibling.name, sibling.identifier, sibling.routing, sibling.address
            )
        })
        .collect();
    let written = call(
        &router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone_id}/rrset"),
        &change_batch_body(&changes, Some("the routing groups the rows ask of")),
    )
    .await;
    assert_eq!(
        written.status, 200,
        "publishing the routing groups: expected 200, got {} with body {}",
        written.status, written.body
    );
    (engine, hosts)
}

/// The client subnet a query states, as a resolver passes it on: the family, how many bits of the
/// address it names, and the octets of the prefix itself.
#[derive(Debug, Clone, Copy)]
struct ClientSubnet {
    /// `FAMILY` ([`FAMILY_IPV4`], [`FAMILY_IPV6`]).
    family: u16,
    /// `SOURCE PREFIX-LENGTH`.
    prefix_bits: u8,
    /// `ADDRESS`, "truncated to the number of bits indicated by the SOURCE PREFIX-LENGTH field".
    address: &'static [u8],
}

/// One query for `name` of type `A`, framed the way a resolver frames it: written as its own
/// octets, so what travels is the message a resolver sends rather than anything the emulator
/// composed, with the client subnet in the OPT record's options when the row states one.
fn query(name: &str, subnet: Option<ClientSubnet>) -> Vec<u8> {
    let mut packet = Packet::new_query(QUERY_ID);
    packet.questions.push(Question::new(
        Name::new(name).expect("a test name"),
        QTYPE::TYPE(simple_dns::TYPE::A),
        QCLASS::CLASS(simple_dns::CLASS::IN),
        false,
    ));
    let mut bytes = packet.build_bytes_vec().expect("the query encodes");
    let Some(subnet) = subnet else {
        return bytes;
    };
    // The option: its code, its length, and the value RFC 7871 § 6 lays out.
    let mut value = subnet.family.to_be_bytes().to_vec();
    value.push(subnet.prefix_bits);
    value.push(0);
    value.extend_from_slice(subnet.address);
    let mut options = CLIENT_SUBNET_OPTION_CODE.to_be_bytes().to_vec();
    options.extend_from_slice(
        &u16::try_from(value.len())
            .expect("a short option")
            .to_be_bytes(),
    );
    options.extend_from_slice(&value);
    // The OPT record: the root owner name, the OPT type, the payload size where a class stands,
    // the extended flags where a TTL stands, and the options as its data.
    bytes.push(0);
    bytes.extend_from_slice(&OPT_TYPE_CODE.to_be_bytes());
    bytes.extend_from_slice(&CLIENT_UDP_PAYLOAD.to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(
        &u16::try_from(options.len())
            .expect("short options")
            .to_be_bytes(),
    );
    bytes.extend_from_slice(&options);
    // One additional record now stands in the message (RFC 1035 § 4.1.1's ARCOUNT).
    bytes[11] = 1;
    bytes
}

/// What one exchange with a name server came to: the response code, whether it claimed authority,
/// the addresses the answer section carries, the owner name and type of the authority section, and
/// the client subnet the reply's own OPT record echoed.
#[derive(Debug)]
struct Answered {
    code: RCODE,
    authoritative: bool,
    addresses: Vec<String>,
    authority: Vec<(String, u16)>,
    /// The echoed client-subnet option as `(family, source prefix length, scope prefix length,
    /// the address octets)`, and `None` for a reply whose OPT record carries none (or that
    /// carries no OPT record at all).
    echoed_subnet: Option<(u16, u8, u8, Vec<u8>)>,
}

/// The client-subnet option the reply `bytes` echoes, read off the octets rather than through the
/// crate under test: what this suite is about is the option a resolver reads on the wire.
///
/// The OPT record is the last record of the message, so it is the one whose data runs to the end:
/// the root owner name, the type, the payload size where a class stands, the extended flags where
/// a TTL stands, the length of its data, and then the options themselves.
fn echoed_subnet(bytes: &[u8]) -> Option<(u16, u8, u8, Vec<u8>)> {
    for start in (0..bytes.len()).rev() {
        if bytes[start] != 0 {
            continue;
        }
        let Some(head) = bytes.get(start + 1..start + 11) else {
            continue;
        };
        if u16::from_be_bytes([head[0], head[1]]) != OPT_TYPE_CODE {
            continue;
        }
        let length = usize::from(u16::from_be_bytes([head[8], head[9]]));
        if start + 11 + length != bytes.len() {
            continue;
        }
        let options = bytes.get(start + 11..)?;
        let head = options.get(..4)?;
        if u16::from_be_bytes([head[0], head[1]]) != CLIENT_SUBNET_OPTION_CODE {
            return None;
        }
        let value = options.get(4..4 + usize::from(u16::from_be_bytes([head[2], head[3]])))?;
        return Some((
            u16::from_be_bytes([*value.first()?, *value.get(1)?]),
            *value.get(2)?,
            *value.get(3)?,
            value.get(4..)?.to_vec(),
        ));
    }
    None
}

/// Ask the name server published under `host` about `name`, exactly as a client following the
/// zone's delegation does: resolve the published host, then exchange one DNS message with the
/// server at the address it resolves to, on behalf of `from`.
fn asked(
    plane: &AuthoritativeDnsPlane,
    case: &str,
    host: &str,
    name: &str,
    subnet: Option<ClientSubnet>,
    from: &Querier,
) -> Answered {
    let addresses = plane.name_server_addresses(host);
    let address = *addresses.first().unwrap_or_else(|| {
        panic!("case {case:?}: the published name server {host:?} must resolve to an address")
    });
    let reply = plane
        .reply(address, DNS_PORT, &query(name, subnet), from)
        .unwrap_or_else(|| {
            panic!("case {case:?}: the server at {address} must answer the query for {name:?}")
        });
    let parsed = Packet::parse(&reply)
        .unwrap_or_else(|error| panic!("case {case:?}: the reply must parse: {error}"));
    assert_eq!(
        parsed.id(),
        QUERY_ID,
        "case {case:?}: the reply must carry the query's own id, got {parsed:?}"
    );
    Answered {
        code: parsed.rcode(),
        authoritative: parsed.has_flags(PacketFlag::AUTHORITATIVE_ANSWER),
        addresses: parsed
            .answers
            .iter()
            .filter_map(|record| match &record.rdata {
                RData::A(address) => {
                    Some(std::net::Ipv4Addr::from(address.address).to_string())
                }
                _other => None,
            })
            .collect(),
        authority: parsed
            .name_servers
            .iter()
            .map(|record| {
                (
                    record.name.to_string().trim_end_matches('.').to_string(),
                    u16::from(record.rdata.type_code()),
                )
            })
            .collect(),
        echoed_subnet: echoed_subnet(&reply),
    }
}

/// An IPv4 client subnet of `prefix_bits` bits over `address`.
const fn ipv4(prefix_bits: u8, address: &'static [u8]) -> Option<ClientSubnet> {
    Some(ClientSubnet {
        family: FAMILY_IPV4,
        prefix_bits,
        address,
    })
}

/// RULE: a geolocation group is answered from the member whose location covers the CLIENT SUBNET
/// the asking resolver stated, most specific cover first; a group with a `*` member answers every
/// query no other member's location covers from it; and a group with none answers NODATA — no
/// record, no error, the zone's own `SOA` in the authority section.
///
/// The rows span the granularity of the covering member (a country, the continent of another
/// country), the country the subnet places in, a subnet no address block places, an IPv6 subnet,
/// a query stating no subnet at all, and a prefix narrower than the block that covers it.
#[tokio::test]
async fn a_geolocation_group_is_answered_by_the_client_subnet_the_query_states() {
    let (engine, hosts) = published_zone().await;
    let plane = name_servers(&engine);
    let host = &hosts[0];
    // (case, the name asked about, the client subnet the query states, the addresses answered)
    let rows: &[(&str, &str, Option<ClientSubnet>, &[&str])] = &[
        (
            "a subnet in a country the group holds a member for",
            "edge.routed.example.com",
            ipv4(24, &[193, 0, 0]),
            &["192.0.2.11"],
        ),
        (
            "a narrower prefix inside the same block",
            "edge.routed.example.com",
            ipv4(32, &[193, 0, 6, 139]),
            &["192.0.2.11"],
        ),
        (
            "a subnet in another country of the continent the group holds a member for",
            "edge.routed.example.com",
            ipv4(24, &[62, 154, 0]),
            &["192.0.2.12"],
        ),
        (
            "a subnet in the other country the group holds a member for",
            "edge.routed.example.com",
            ipv4(24, &[210, 128, 0]),
            &["192.0.2.13"],
        ),
        (
            "a subnet of a registry's own block, on the continent a member covers",
            "edge.routed.example.com",
            ipv4(24, &[202, 12, 29]),
            &["192.0.2.14"],
        ),
        (
            "another block of the same country and continent",
            "edge.routed.example.com",
            ipv4(24, &[1, 1, 1]),
            &["192.0.2.14"],
        ),
        (
            "a subnet on a continent no member of the group covers",
            "edge.routed.example.com",
            ipv4(24, &[8, 8, 8]),
            &[],
        ),
        (
            "a subnet no address block places at all",
            "edge.routed.example.com",
            ipv4(24, &[203, 0, 113]),
            &[],
        ),
        (
            "an IPv6 client subnet, which no block places",
            "edge.routed.example.com",
            Some(ClientSubnet {
                family: FAMILY_IPV6,
                prefix_bits: 32,
                address: &[0x20, 0x01, 0x0d, 0xb8],
            }),
            &[],
        ),
        (
            "a query stating no client subnet at all",
            "edge.routed.example.com",
            None,
            &[],
        ),
        (
            "the covered country, where the group holds a default member too",
            "any.routed.example.com",
            ipv4(24, &[193, 0, 0]),
            &["192.0.2.21"],
        ),
        (
            "a country no member covers, answered by the default member",
            "any.routed.example.com",
            ipv4(24, &[8, 8, 8]),
            &["192.0.2.22"],
        ),
        (
            "no client subnet at all, answered by the default member",
            "any.routed.example.com",
            None,
            &["192.0.2.22"],
        ),
    ];
    for (case, name, subnet, expected) in rows {
        let answered = asked(&plane, case, host, name, *subnet, &Querier::nowhere());
        assert_eq!(
            answered.code,
            RCODE::NoError,
            "case {case:?}: a query inside the zone is answered without error, got {answered:?}"
        );
        assert!(
            answered.authoritative,
            "case {case:?}: the zone's own name server answers with authority, got {answered:?}"
        );
        let expected: Vec<String> = expected.iter().map(|value| (*value).to_string()).collect();
        assert_eq!(
            answered.addresses, expected,
            "case {case:?}: expected {expected:?}, got {answered:?}"
        );
        // A group that selects no member at all answers NODATA, which carries the zone's own
        // `SOA` so a resolver can cache the absence (RFC 2308 § 2.2).
        let soa: Vec<String> = answered
            .authority
            .iter()
            .filter(|(_name, record_type)| *record_type == SOA_TYPE_CODE)
            .map(|(name, _record_type)| name.clone())
            .collect();
        let expected_soa: Vec<String> = if expected.is_empty() {
            vec![ZONE.to_string()]
        } else {
            Vec::new()
        };
        assert_eq!(
            soa, expected_soa,
            "case {case:?}: expected the authority section to hold {expected_soa:?}, got \
             {answered:?}"
        );
        // A resolver that stated a client subnet is told which subnet the answer was read for,
        // in the reply's own OPT record (RFC 7871 § 7.3): the family, the prefix length and the
        // address octets it sent, with the scope the answer holds for.
        let expected_echo = subnet.map(|subnet| {
            (
                subnet.family,
                subnet.prefix_bits,
                subnet.prefix_bits,
                subnet.address.to_vec(),
            )
        });
        assert_eq!(
            answered.echoed_subnet, expected_echo,
            "case {case:?}: expected the reply to echo {expected_echo:?}, got {answered:?}"
        );
    }
}

/// RULE: a geoproximity group is answered from the member whose place is NEAREST the querier —
/// the place being the Region named, the Region a Local Zone group extends, or the coordinates
/// stated — with each member's bias expanding or shrinking how far its place reaches.
///
/// The rows span the three forms of a geoproximity location, the Region the querier sits in
/// (three of them, each nearest a different member), and a bias wide enough to carry a far
/// location past a near one.
#[tokio::test]
async fn a_geoproximity_group_is_answered_by_the_place_nearest_the_querier() {
    let (engine, hosts) = published_zone().await;
    let plane = name_servers(&engine);
    let host = &hosts[0];
    // (case, the name asked about, the Region the querier sits in, the address answered)
    let rows: &[(&str, &str, &str, &str)] = &[
        (
            "a querier in the Region one member names",
            "plain.routed.example.com",
            "us-west-2",
            "192.0.2.31",
        ),
        (
            "a querier nearer the other member's Region",
            "plain.routed.example.com",
            "ap-southeast-1",
            "192.0.2.30",
        ),
        (
            "a querier on a third continent, nearest the first member",
            "plain.routed.example.com",
            "eu-west-1",
            "192.0.2.31",
        ),
        (
            "a querier near the coordinates one member states",
            "coords.routed.example.com",
            "eu-west-1",
            "192.0.2.40",
        ),
        (
            "a querier near the Region the other member of that group names",
            "coords.routed.example.com",
            "us-west-1",
            "192.0.2.41",
        ),
        (
            "a querier near the Region a Local Zone group extends",
            "zonegroup.routed.example.com",
            "us-west-1",
            "192.0.2.50",
        ),
        (
            "a querier near the Region the other member of that group names",
            "zonegroup.routed.example.com",
            "eu-west-2",
            "192.0.2.51",
        ),
        (
            "an expansion and a shrink that together carry the far member past the near one",
            "biased.routed.example.com",
            "us-west-2",
            "192.0.2.61",
        ),
        (
            "an expansion that reaches a querier standing beside the nearer member",
            "stretched.routed.example.com",
            "eu-west-1",
            "192.0.2.71",
        ),
        (
            "a querier the expanded member is nearest anyway",
            "stretched.routed.example.com",
            "us-west-2",
            "192.0.2.71",
        ),
    ];
    for (case, name, region, expected) in rows {
        let answered = asked(
            &plane,
            case,
            host,
            name,
            None,
            &Querier::in_region(region),
        );
        assert_eq!(
            answered.code,
            RCODE::NoError,
            "case {case:?}: a query inside the zone is answered without error, got {answered:?}"
        );
        assert_eq!(
            answered.addresses,
            vec![(*expected).to_string()],
            "case {case:?}: a querier in {region} is answered with {expected}, got {answered:?}"
        );
    }
}

/// RULE: a querier no place is known for leaves a geoproximity group with nothing to measure
/// between its members, so the group is answered as a group whose policy cannot be applied is —
/// one of its members, never nothing at all.
///
/// The rows span what leaves the querier unplaced: a carrier that states no Region, and a Region
/// whose geographic location is not published.
#[tokio::test]
async fn a_querier_no_place_is_known_for_is_still_answered() {
    let (engine, hosts) = published_zone().await;
    let plane = name_servers(&engine);
    let host = &hosts[0];
    let members = ["192.0.2.30".to_string(), "192.0.2.31".to_string()];
    // (case, the querier the query was carried for)
    let rows: &[(&str, Querier)] = &[
        ("a carrier that states no Region", Querier::nowhere()),
        (
            "a Region whose location is not published",
            Querier::in_region("us-gov-west-1"),
        ),
        (
            "a value naming no Region at all",
            Querier::in_region("not-a-region"),
        ),
    ];
    for (case, from) in rows {
        let answered = asked(
            &plane,
            case,
            host,
            "plain.routed.example.com",
            None,
            from,
        );
        assert_eq!(
            answered.code,
            RCODE::NoError,
            "case {case:?}: the query is still answered without error, got {answered:?}"
        );
        assert_eq!(
            answered.addresses.len(),
            1,
            "case {case:?}: exactly one member of the group answers, got {answered:?}"
        );
        assert!(
            members.contains(&answered.addresses[0]),
            "case {case:?}: the answer is one of the group's own values {members:?}, got \
             {answered:?}"
        );
    }
}
