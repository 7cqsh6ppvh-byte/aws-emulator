// SPDX-License-Identifier: CC0-1.0

//! The CIDR MATCHES a reporting operation of this service narrows a route listing with, and
//! the one reading it gives them.
//!
//! Two operations select routes by prefix — `GetNetworkRoutes` over a route table of a global
//! network and `ListCoreNetworkRoutingInformation` over one segment's routes at one edge — and
//! both carry the same four matches: an EXACT block, a LONGEST PREFIX match, a SUBNET-OF match
//! and a SUPERNET-OF match (`smithy_query query="operation"
//! operation="GetNetworkRoutes,ListCoreNetworkRoutingInformation"`; the first spells its exact
//! match `ExactCidrMatches` and the second `ExactPrefixMatches`, and the other three carry the
//! same member names). One reading of them lives here, so the two listings cannot select
//! differently for the same values.

use super::*;

use ::ipnet::IpNet;

/// See [`FIELD_EXACT_CIDR_MATCHES`]: the member `ListCoreNetworkRoutingInformation` carries
/// its exact-block match in, which `GetNetworkRoutes` spells `ExactCidrMatches`.
pub const FIELD_EXACT_PREFIX_MATCHES: &str = "exactPrefixMatches";

/// The prefix `value` names, or `None` where it names none.
///
/// A CIDR match is written as a block (`10.0.1.0/30`), and a bare address is the block that
/// holds only it — the `/32` or `/128` a longest-prefix match of one address is looked up as
/// — so both spellings name a prefix and are compared as one. Host bits are dropped
/// ([`IpNet::trunc`]), so one prefix has one reading however the caller spelled it.
pub fn prefix(value: &str) -> Option<IpNet> {
    if let Ok(network) = value.parse::<IpNet>() {
        return Some(network.trunc());
    }
    value
        .parse::<::std::net::IpAddr>()
        .ok()
        .map(|address| IpNet::from(address).trunc())
}

/// The four CIDR match lists a request carries, each with the input member that carried it —
/// which is the member a refusal names, and the one thing the two listings spell differently.
#[derive(Debug, Clone, Copy)]
pub struct RequestedCidrMatches<'a> {
    /// The EXACT block a route's own prefix has to be ([`FIELD_EXACT_CIDR_MATCHES`] /
    /// [`FIELD_EXACT_PREFIX_MATCHES`]).
    pub exact: (&'static str, Option<&'a [String]>),
    /// The traffic whose most specific matching route is wanted
    /// ([`FIELD_LONGEST_PREFIX_MATCHES`]).
    pub longest: (&'static str, Option<&'a [String]>),
    /// The prefix a route's own has to be a subnet of ([`FIELD_SUBNET_OF_MATCHES`]).
    pub subnet_of: (&'static str, Option<&'a [String]>),
    /// The prefix a route's own has to encompass ([`FIELD_SUPERNET_OF_MATCHES`]).
    pub supernet_of: (&'static str, Option<&'a [String]>),
}

impl<'a> RequestedCidrMatches<'a> {
    /// The four lists with the member that carried each, so a caller can bound every one of
    /// them before any of it is read.
    pub fn lists(&self) -> [(&'static str, &'a [String]); 4] {
        [self.exact, self.longest, self.subnet_of, self.supernet_of]
            .map(|(member, values)| (member, values.unwrap_or_default()))
    }
}

/// The CIDR matches a request carries, each value read as the prefix it names.
#[derive(Debug, Default)]
pub struct CidrMatches {
    /// The exact blocks wanted.
    exact: Vec<IpNet>,
    /// The traffic whose most specific matching route is wanted.
    longest: Vec<IpNet>,
    /// The prefixes a route's own has to be a subnet of.
    subnet_of: Vec<IpNet>,
    /// The prefixes a route's own has to encompass.
    supernet_of: Vec<IpNet>,
}

impl CidrMatches {
    /// Read every CIDR match `requested` carries, refusing a value that names no prefix on the
    /// member that carried it: a match this service cannot read would otherwise narrow the
    /// answer by nothing, which reads as "no route matches" rather than "that is not a CIDR
    /// block".
    ///
    /// The LENGTH of each list is bounded by the caller, in the one walk where it bounds every
    /// other value-match filter the same request carries
    /// ([`check_filter_values`]) — selecting compares each route held against each value a
    /// match carries, so the work is the product of the two, and that walk is what caps the
    /// caller's factor of it before anything here is read.
    pub fn read(requested: RequestedCidrMatches<'_>) -> Result<Self, ValidationException> {
        Ok(Self {
            exact: prefixes(requested.exact)?,
            longest: prefixes(requested.longest)?,
            subnet_of: prefixes(requested.subnet_of)?,
            supernet_of: prefixes(requested.supernet_of)?,
        })
    }

    /// The prefixes that answer the LONGEST PREFIX matches carried, over the prefixes `held`
    /// holds — which is what [`Self::selects`] needs beside one route's own prefix.
    ///
    /// A longest-prefix match is the most specific route whose block holds the traffic, so for
    /// each value it is the matching route with the greatest prefix length — and at most one
    /// route answers it, since two blocks of the same length either are the same block or are
    /// disjoint. A value no route's block holds is answered by no route at all. It is a
    /// property of the WHOLE listing rather than of one route, which is why it is computed
    /// once over everything held.
    pub fn most_specific(&self, held: &[IpNet]) -> BTreeSet<IpNet> {
        self.longest
            .iter()
            .filter_map(|value| {
                held.iter()
                    .filter(|candidate| candidate.contains(value))
                    .max_by_key(|candidate| candidate.prefix_len())
                    .copied()
            })
            .collect()
    }

    /// Whether the route whose own prefix is written `held` satisfies every CIDR match carried,
    /// where `most_specific` is [`Self::most_specific`] over the whole listing.
    ///
    /// A prefix that names no block satisfies no comparison with one, so such a route is
    /// reported only where the request carries no CIDR match at all.
    pub fn selects(&self, held: Option<&str>, most_specific: &BTreeSet<IpNet>) -> bool {
        match held.and_then(prefix) {
            Some(held) => self.select(held, most_specific),
            None => !self.any(),
        }
    }

    /// Whether `held`, one route's own prefix, satisfies every CIDR match carried.
    ///
    /// Each match NARROWS the answer and they combine: a route is reported only where every
    /// match given selects it, and one match selects it where ANY of its values does. One
    /// prefix is a SUBNET of another where that other holds every address of it, which is
    /// also what makes the other its SUPERNET, so one containment test states both
    /// directions.
    fn select(&self, held: IpNet, most_specific: &BTreeSet<IpNet>) -> bool {
        if !self.exact.is_empty() && !self.exact.contains(&held) {
            return false;
        }
        if !self.longest.is_empty() && !most_specific.contains(&held) {
            return false;
        }
        if !self.subnet_of.is_empty()
            && !self.subnet_of.iter().any(|wanted| wanted.contains(&held))
        {
            return false;
        }
        if !self.supernet_of.is_empty()
            && !self.supernet_of.iter().any(|wanted| held.contains(wanted))
        {
            return false;
        }
        true
    }

    /// Whether any CIDR match is carried at all.
    fn any(&self) -> bool {
        !self.exact.is_empty()
            || !self.longest.is_empty()
            || !self.subnet_of.is_empty()
            || !self.supernet_of.is_empty()
    }
}

/// Read one CIDR match list, whose length the caller has already bounded (see
/// [`CidrMatches::read`]).
fn prefixes(
    (member, values): (&'static str, Option<&[String]>),
) -> Result<Vec<IpNet>, ValidationException> {
    let values = values.unwrap_or_default();
    values
        .iter()
        .map(|value| {
            prefix(value).ok_or_else(|| {
                field_rejection(
                    member,
                    REASON_FIELD_VALIDATION_FAILED,
                    format!("{value} is not a CIDR block"),
                )
            })
        })
        .collect()
}
