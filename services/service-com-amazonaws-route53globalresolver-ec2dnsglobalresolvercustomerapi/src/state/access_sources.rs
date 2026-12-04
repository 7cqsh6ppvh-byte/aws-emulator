// SPDX-License-Identifier: CC0-1.0

//! The access source of a DNS View, as this emulator holds it.
//!
//! An access source is what a DNS View answers queries FOR: either an IP address range
//! (`cidr`, with the address family it is written in) or a Cloud WAN core network endpoint
//! and the segment of it the queries arrive on, over one DNS protocol
//! (`smithy_query(query="shape",shape="AccessSourcesItem")`). The record, the reading of a
//! create request's members and the refusals that reading settles live here, so the five
//! operations of the resource — create, get, list, update and delete — cannot disagree
//! about any of them.

use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::time::SystemTime;

use crate::ops::types::{
    AccessSourcesItem, CreateAccessSourceInput, ResourceNotFoundException, ValidationException,
    DNS_PROTOCOL_VALUES, IP_ADDRESS_TYPE_VALUES,
};

use super::CrResourceStatus;

/// The ARN resource prefix of an access source.
pub const ACCESS_SOURCE_RESOURCE: &str = "access-source";

/// How this service's own refusal messages spell the access source resource kind — the
/// API's spelling, as [`super::GLOBAL_RESOLVER_KIND`] is for a resolver.
pub const ACCESS_SOURCE_KIND: &str = "AccessSource";

/// The leading characters of every access source id this service mints, and so of every
/// `ListAccessSources` page token.
pub const ACCESS_SOURCE_ID_PREFIX: &str = "as-";

/// The most access sources one DNS View holds at once.
///
/// The emulator's own ceiling, for the reason [`super::MAX_DNS_VIEWS_PER_RESOLVER`] states:
/// a create past it is the modelled `ServiceQuotaExceededException` (HTTP 402) rather than
/// unbounded growth of the store.
pub const MAX_ACCESS_SOURCES_PER_DNS_VIEW: usize = 100;

/// The member a refusal of a request's IP address range attributes itself to.
const CIDR_MEMBER: &str = "cidr";

/// The member a refusal of a request's address family attributes itself to.
const IP_ADDRESS_TYPE_MEMBER: &str = "ipAddressType";

/// The member a refusal of a request's DNS protocol attributes itself to.
const PROTOCOL_MEMBER: &str = "protocol";

/// `DnsProtocol` — the protocol an access source sends its DNS queries over
/// (`smithy_query(query="shape",shape="DnsProtocol")`: DO53 | DOH | DOT).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DnsProtocol {
    /// `DO53` — DNS over UDP/TCP port 53.
    Do53,
    /// `DOH` — DNS over HTTPS.
    Doh,
    /// `DOT` — DNS over TLS.
    Dot,
}

impl DnsProtocol {
    /// The value this protocol serializes as.
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Do53 => "DO53",
            Self::Doh => "DOH",
            Self::Dot => "DOT",
        }
    }

    /// Parse a wire value, or `None` when it is not one the model declares.
    pub fn from_wire(value: &str) -> Option<Self> {
        match value {
            "DO53" => Some(Self::Do53),
            "DOH" => Some(Self::Doh),
            "DOT" => Some(Self::Dot),
            _ => None,
        }
    }
}

/// `IpAddressType` — the address family an access source's IP range is written in
/// (`smithy_query(query="shape",shape="IpAddressType")`: IPV4 | IPV6 | NONE). Distinct from
/// a Global Resolver's own ([`super::GlobalResolverIpAddressType`]), which is a different
/// shape with a different set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpAddressType {
    /// `IPV4`.
    Ipv4,
    /// `IPV6`.
    Ipv6,
    /// `NONE` — the source names no IP range of its own.
    None,
}

impl IpAddressType {
    /// The value this family serializes as.
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Ipv4 => "IPV4",
            Self::Ipv6 => "IPV6",
            Self::None => "NONE",
        }
    }

    /// Parse a wire value, or `None` when it is not one the model declares.
    pub fn from_wire(value: &str) -> Option<Self> {
        match value {
            "IPV4" => Some(Self::Ipv4),
            "IPV6" => Some(Self::Ipv6),
            "NONE" => Some(Self::None),
            _ => None,
        }
    }
}

/// The family an access source created without naming one carries: the `@default` the
/// create's own member declares (`CreateAccessSourceInput$ipAddressType`, default `IPV4`).
pub const DEFAULT_CREATED_IP_ADDRESS_TYPE: IpAddressType = IpAddressType::Ipv4;

/// What a `CreateAccessSource` request asks this service to hold — every member a record
/// keeps, read out of the request before an id is minted for it.
///
/// Reading the request once, here, is what lets the create compare an idempotent replay
/// against the record it already minted without restating any of these rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestedAccessSource {
    /// `dnsViewId` — the parent view.
    pub dns_view_id: String,
    /// `coreNetworkEndpointId`.
    pub core_network_endpoint_id: Option<String>,
    /// `segment`.
    pub segment: Option<String>,
    /// `name`.
    pub name: Option<String>,
    /// `cidr`, empty when the request named none (the member's own default).
    pub cidr: String,
    /// `ipAddressType`.
    pub ip_address_type: IpAddressType,
    /// `protocol`.
    pub protocol: DnsProtocol,
    /// The tags the request carried.
    pub tags: BTreeMap<String, String>,
}

impl RequestedAccessSource {
    /// Read a create request, or answer the modelled 400 for a member this service refuses.
    ///
    /// The per-member layer is already behind this: the framework's pre-handler walk refuses
    /// an absent `@required` member, a value outside a declared `@length` or `@pattern`, and
    /// one outside an enum shape's set. What it does not state is the GRAMMAR of a string the
    /// model bounds only by length — so the range is read here — nor which value this service
    /// HOLDS for an enum member, which is why the two enum members are mapped onto this
    /// module's own types rather than kept as text; the refusal that mapping cannot avoid
    /// names the set the model declares.
    pub fn of(input: &CreateAccessSourceInput) -> Result<Self, ValidationException> {
        let protocol = DnsProtocol::from_wire(&input.protocol).ok_or_else(|| {
            super::field_validation(
                PROTOCOL_MEMBER,
                format!("must be one of {}", DNS_PROTOCOL_VALUES.join(", ")),
            )
        })?;
        // The member carries a `@default`, so an absent one arrives as the empty string
        // rather than as no member at all: that is the default the model documents.
        let ip_address_type = match input.ip_address_type.as_str() {
            "" => DEFAULT_CREATED_IP_ADDRESS_TYPE,
            value => IpAddressType::from_wire(value).ok_or_else(|| {
                super::field_validation(
                    IP_ADDRESS_TYPE_MEMBER,
                    format!("must be one of {}", IP_ADDRESS_TYPE_VALUES.join(", ")),
                )
            })?,
        };
        Ok(Self {
            dns_view_id: input.dns_view_id.clone(),
            core_network_endpoint_id: input.core_network_endpoint_id.clone(),
            segment: input.segment.clone(),
            name: input.name.clone(),
            cidr: validated_cidr(input.cidr.as_deref())?,
            ip_address_type,
            protocol,
            tags: super::tags_of(input.tags.as_ref()),
        })
    }
}

/// An access source, as this emulator holds it.
#[derive(Debug, Clone)]
pub struct AccessSource {
    /// `id`.
    pub id: String,
    /// `arn`.
    pub arn: String,
    /// Every member the create request asked for, unchanged since it was read.
    pub asked: RequestedAccessSource,
    /// `clientToken` — the caller's, or the one this service minted for it.
    pub client_token: String,
    /// `status`.
    pub status: CrResourceStatus,
    /// `createdAt`.
    pub created_at: SystemTime,
    /// `updatedAt`.
    pub updated_at: SystemTime,
    /// When the clock owes this source its terminal status.
    pub operational_at: SystemTime,
}

impl AccessSource {
    /// The access source counterpart of [`super::GlobalResolver::settle`]: a source being
    /// provisioned reports its non-terminal status until the instant stored on the record
    /// falls due.
    pub(super) fn settle(&mut self, now: SystemTime) {
        let pending = matches!(
            self.status,
            CrResourceStatus::Creating | CrResourceStatus::Updating
        );
        if pending && now >= self.operational_at {
            self.status = CrResourceStatus::Operational;
            self.updated_at = self.operational_at;
        }
    }

    /// Whether this record is the one `CreateAccessSource` would mint for `asked` — the
    /// comparison an idempotent replay makes before answering with it, so a `clientToken`
    /// reused with DIFFERENT parameters conflicts instead of quietly answering with the
    /// first call's source.
    pub fn matches_create(&self, asked: &RequestedAccessSource) -> bool {
        &self.asked == asked
    }

    /// This source as the wire carries it — the ONE place the reported members of an access
    /// source are computed, so a create, a get and a list page cannot disagree about any of
    /// them.
    pub fn item(&self) -> AccessSourcesItem {
        AccessSourcesItem {
            id: self.id.clone(),
            arn: self.arn.clone(),
            // `cidr` carries a `@default` of the empty string, so a source that names no IP
            // range reports that rather than no member.
            cidr: Some(self.asked.cidr.clone()),
            core_network_endpoint_id: self.asked.core_network_endpoint_id.clone(),
            segment: self.asked.segment.clone(),
            name: self.asked.name.clone(),
            dns_view_id: self.asked.dns_view_id.clone(),
            ip_address_type: Some(self.asked.ip_address_type.as_wire().to_string()),
            protocol: self.asked.protocol.as_wire().to_string(),
            status: self.status.as_wire().to_string(),
            created_at: ::aws_smithy_types::DateTime::from(self.created_at),
            updated_at: ::aws_smithy_types::DateTime::from(self.updated_at),
        }
    }

    /// Whether this source satisfies every filter the request named, by the rule
    /// [`super::matches_filters`] states.
    pub fn matches_filters(&self, filters: Option<&HashMap<String, Vec<String>>>) -> bool {
        super::matches_filters(filters, |key| match key {
            "arn" => Some(self.arn.clone()),
            "cidr" => Some(self.asked.cidr.clone()),
            "coreNetworkEndpointId" => self.asked.core_network_endpoint_id.clone(),
            "dnsViewId" => Some(self.asked.dns_view_id.clone()),
            "id" => Some(self.id.clone()),
            "ipAddressType" => Some(self.asked.ip_address_type.as_wire().to_string()),
            "name" => self.asked.name.clone(),
            "protocol" => Some(self.asked.protocol.as_wire().to_string()),
            "segment" => self.asked.segment.clone(),
            "status" => Some(self.status.as_wire().to_string()),
            _ => None,
        })
    }
}

/// The members a `ListAccessSources` filter may name, each the one it is spelled with in the
/// item the list reports (`smithy_query(query="shape",shape="AccessSourcesItem")`); the list
/// carries only the members whose value is a single string, because a filter selects by
/// equality.
pub const ACCESS_SOURCE_FILTER_KEYS: &[&str] = &[
    "arn",
    "cidr",
    "coreNetworkEndpointId",
    "dnsViewId",
    "id",
    "ipAddressType",
    "name",
    "protocol",
    "segment",
    "status",
];

/// How a refusal of a `ListAccessSources` filter names the resource it lists
/// ([`super::unknown_filter`]).
pub const ACCESS_SOURCE_LISTED: &str = "an access source";

/// An access source id for sequence number `sequence`, under the constraint
/// [`super::resolver_id`] states.
pub fn access_source_id(sequence: u64) -> String {
    format!("{ACCESS_SOURCE_ID_PREFIX}{sequence:012x}")
}

/// The modelled 404 for an access source id that names nothing in the store, in the wording
/// every path of this service that resolves a resource by its own id answers with
/// ([`super::not_found`]).
pub fn access_source_not_found(id: &str) -> ResourceNotFoundException {
    super::not_found(ACCESS_SOURCE_KIND, id)
}

/// The IP address range a create asks for, or the modelled 400.
///
/// `Cidr` is a plain string in the model, bounded only by a `@length` of 0..43 — the longest
/// text form an IPv6 block has — so the GRAMMAR is this service's to enforce: an address of
/// either family, parsed by the standard library rather than by hand, and a prefix length no
/// wider than that family has bits. An absent or empty member is the member's own default
/// (the empty string): a source that names no range at all.
fn validated_cidr(value: Option<&str>) -> Result<String, ValidationException> {
    let value = value.unwrap_or_default();
    if value.is_empty() {
        return Ok(String::new());
    }
    let refused = |reason: &str| {
        super::field_validation(
            CIDR_MEMBER,
            format!("{value:?} is not an IP address range: {reason}"),
        )
    };
    let (address, prefix) = value
        .split_once('/')
        .ok_or_else(|| refused("a range is an address and a prefix length, separated by '/'"))?;
    let address: IpAddr = address
        .parse()
        .map_err(|_| refused("the part before '/' is not an IP address"))?;
    let bits = match address {
        IpAddr::V4(_) => 32,
        IpAddr::V6(_) => 128,
    };
    let prefix: u32 = prefix
        .parse()
        .map_err(|_| refused("the part after '/' is not a prefix length"))?;
    if prefix > bits {
        return Err(refused(&format!(
            "a prefix length of this address family is at most {bits}"
        )));
    }
    Ok(value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A range is read by its own grammar, not by the shape of one example: an address of
    /// either family with a prefix length that family has bits for is a range, and anything
    /// else is refused naming the member.
    #[test]
    fn a_range_is_an_address_and_a_prefix_length_its_family_has_bits_for() {
        // Rows span what the rule generalises over: the family, the prefix length (including
        // each published bound and one past it), and the ways the text is not a range at all.
        let rows: [(&str, Option<&str>, bool); 14] = [
            ("no member at all", None, true),
            ("the member's own default", Some(""), true),
            ("an IPv4 block", Some("10.0.0.0/8"), true),
            ("an IPv4 host route", Some("192.0.2.1/32"), true),
            ("every IPv4 address", Some("0.0.0.0/0"), true),
            ("an IPv4 prefix past 32", Some("10.0.0.0/33"), false),
            ("an IPv6 block", Some("2001:db8::/32"), true),
            ("an IPv6 host route", Some("2001:db8::1/128"), true),
            ("an IPv6 prefix past 128", Some("2001:db8::/129"), false),
            ("an address with no prefix", Some("10.0.0.0"), false),
            ("a prefix with no address", Some("/8"), false),
            ("a prefix that is not a number", Some("10.0.0.0/eight"), false),
            ("a negative prefix", Some("10.0.0.0/-1"), false),
            ("not an address at all", Some("ten-dot-zero/8"), false),
        ];
        for (case, value, accepted) in rows {
            let read = validated_cidr(value);
            assert_eq!(
                read.is_ok(),
                accepted,
                "case {case:?}: expected accepted={accepted}, got {read:?}"
            );
            match read {
                Ok(held) => assert_eq!(
                    held,
                    value.unwrap_or_default(),
                    "case {case:?}: expected the value as supplied, got {held:?}"
                ),
                Err(refusal) => assert!(
                    refusal.message.starts_with(&format!("{CIDR_MEMBER}: ")),
                    "case {case:?}: expected the refusal to name the member, got {:?}",
                    refusal.message
                ),
            }
        }
    }
}
