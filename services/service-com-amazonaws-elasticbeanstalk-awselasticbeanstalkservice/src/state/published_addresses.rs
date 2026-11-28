// SPDX-License-Identifier: CC0-1.0

//! The addresses an environment PUBLISHES, and the reading of a host built from
//! one of them.
//!
//! `EnvironmentDescription$CNAME` is "the URL to the CNAME for this environment"
//! and `EndpointURL` is "for load-balanced, autoscaling environments, the URL to
//! the LoadBalancer. For single-instance environments, the IP address of the
//! instance" (`smithy_query(query="operation", operation="DescribeEnvironments")`).
//! Both are addresses a client READS out of the API and then DIALS: it sends its
//! traffic to one, writes it into a health check, or splits the prefix out of the
//! CNAME and hands it back to `CheckDNSAvailability` ("the fully qualified CNAME
//! to reserve when CreateEnvironment is called with the provided prefix").
//!
//! So each of them has to be an address THIS EMULATOR ANSWERS AT. A name in a
//! zone Amazon Web Services serves resolves nowhere near this process or, worse,
//! at genuine infrastructure, and a name minted under the loopback zone resolves
//! at no client of this emulator either — publishing either one hands a client an
//! address that leads nowhere, which is no address at all. What this emulator
//! answers at is the socket the environment plane is served on
//! ([`super::environment_plane_endpoint`]), so every address published here is
//! that socket's `host:port` followed by the path that says WHICH of this
//! service's addresses the request is for.
//!
//! What each of the two addresses:
//!
//! * the CNAME is the address the environment's CNAME PREFIX is served at in its
//!   Region ([`environment_cname`], over [`super::environment_plane_path`]): the
//!   prefix is IN it, which is the documented route back to it, and a
//!   `SwapEnvironmentCNAMEs` moves these whole addresses between two
//!   environments, which is what makes the other environment's application answer
//!   there;
//! * the `EndpointURL` is the environment's OWN address
//!   ([`Environment::endpoint_url`], over
//!   [`super::environment_own_plane_path`]), keyed by its `EnvironmentId`: what
//!   answers BEHIND the name — the load balancer its configuration provisions, or
//!   its single instance — stays with its environment when a swap moves the
//!   names, so this address goes on reaching its own application.
//!
//! The NAME Elastic Beanstalk's own zone forms for a prefix is a different value,
//! reported where the service reports ON a name rather than handing out an address
//! ([`fully_qualified_cname`], `CheckDNSAvailability$FullyQualifiedCNAME`): a
//! question about a name, answered whether or not anything answers at it.
//!
//! A client that resolved a name of its own to this emulator is served the same
//! environment: such a host is read back by [`published_host`] — the name a CNAME
//! prefix forms in a Region, or the host of an environment's load balancer — which
//! is how a request that named one in its `Host` is served the environment that
//! carries it.

use super::*;

use ::service_common::data_plane_addressing as addressing;

/// The DNS label naming the load-balancing service in the host a load balancer is
/// published under, as Amazon Web Services publishes one
/// (`<load balancer>.<region>.elb.<domain>`).
pub const LOAD_BALANCER_SEGMENT: &str = "elb";

/// WHERE this emulator publishes an environment's addresses: the `host:port` the
/// environment plane is served on, which every address an environment publishes
/// is reached at.
///
/// Resolved once per launching call ([`published_addressing`]) and STORED on the
/// environment, so every later read of that environment reports the addresses its
/// launch published rather than ones re-derived from the reading caller's own
/// request.
#[derive(Debug, Clone)]
pub struct PublishedAddressing {
    /// The `host:port` the environment plane answers at
    /// ([`super::environment_plane_authority`]).
    pub plane_authority: String,
}

/// The addressing the emulator serving `ctx` publishes an environment's addresses
/// from, opening the socket the environment plane is served on if this is the
/// first call that needed it ([`super::environment_plane_authority`]).
pub async fn published_addressing<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &smithy_server_runtime::OperationContext<'_>,
) -> PublishedAddressing {
    PublishedAddressing {
        plane_authority: environment_plane_authority(engine, ctx).await,
    }
}

/// The DNS zone an Elastic Beanstalk CNAME prefix forms its fully qualified NAME
/// in: `<prefix>.<region>.elasticbeanstalk.com`.
///
/// The zone the service's own published names sit in, which is what
/// `CheckDNSAvailability` REPORTS ON ([`fully_qualified_cname`]) — a question about
/// a name, answered whether or not anything of this emulator answers at it. It is
/// NOT where an address a client DIALS may sit: a name in a zone Amazon Web
/// Services serves resolves nowhere near this process, so every address this
/// service hands a client is one this emulator answers at instead
/// ([`environment_cname`], [`Environment::endpoint_url`]).
pub const CNAME_ZONE: &str = "elasticbeanstalk.com";

/// The fully qualified DNS NAME the CNAME prefix `cname_prefix` forms in `region` —
/// what `CheckDNSAvailability$FullyQualifiedCNAME` reports, "the fully qualified
/// CNAME to reserve when CreateEnvironment is called with the provided prefix".
///
/// A NAME the report is ABOUT, in the zone Elastic Beanstalk publishes its
/// environments' names in ([`CNAME_ZONE`]): what a caller does with it is read
/// `Available` beside it and then create an environment under that prefix. The
/// address that environment is then REACHED at is the other value, announced in
/// the zone this emulator answers in ([`environment_cname`]).
///
/// The PREFIX is the first label, exactly as the caller wrote it, because that is
/// the documented route back to it: a client splits the first dot-label off a
/// published name and hands it to `CheckDNSAvailability`. The REGION is the label
/// behind it, read through the Region grammar every model's ARN pattern states for
/// that field (`::service_common::arn::region_label`) so no value a request
/// carried can make the reported name name an authority the caller chose.
///
/// The same prefix in two Regions is two names, which is why the Region is part of
/// the name and `CheckDNSAvailability` reports on the two separately.
pub fn fully_qualified_cname(region: &str, cname_prefix: &str) -> String {
    format!("{cname_prefix}.{}.{CNAME_ZONE}", published_region(region))
}

/// The ADDRESS an ENVIRONMENT publishes as its `CNAME`, which a client DIALS: the
/// `host:port` the environment plane answers at, then the path that names the
/// CNAME prefix this environment carries in its Region
/// ([`super::environment_plane_path`]).
///
/// The published value is an address and so has to lead back to this process: the
/// socket the plane is served on is where this emulator answers an environment's
/// traffic, and the prefix and the Region are what say WHICH environment a request
/// to it is for. The prefix travels IN the address, so the documented route back to
/// it is the same one the reported name offers ([`fully_qualified_cname`]) and the
/// address reads back as that prefix in that Region
/// ([`super::environment_address_parts`], [`super::environment_serving_cname_prefix`]).
///
/// The prefix is folded into one DNS label ([`addressing::dns_label`]) before it
/// reaches the address: a `:` in it would move the port and a `/` the path, so a
/// caller-supplied prefix (or an `EnvironmentName` the generated prefix is derived
/// from) could otherwise make the published address name a host of the caller's
/// choosing. DNS compares labels case-insensitively and this store does too
/// ([`super::environment_serving_cname_prefix`]), so the folded label still names
/// the prefix the environment holds and `CheckDNSAvailability` still reports it
/// taken.
///
/// A `SwapEnvironmentCNAMEs` exchanges these whole addresses between two
/// environments: what moves is the name, and a request to it is served by the
/// environment carrying that name now.
pub fn environment_cname(plane_authority: &str, region: &str, cname_prefix: &str) -> String {
    format!(
        "{plane_authority}{}",
        environment_plane_path(
            published_region(region),
            &addressing::dns_label(cname_prefix)
        )
    )
}

/// The DNS name of the load balancer `load_balancer_name` of an environment in
/// `region`, as Amazon Web Services publishes one
/// (`<load balancer>.<region>.elb.<domain>`).
///
/// The form [`published_host`] reads a load balancer's host back in, for a client
/// that resolved such a name to this emulator: the load balancer's own name as one
/// DNS label ([`addressing::dns_label`]), then the Region and the load-balancing
/// service's label under `zone`. No member publishes it — a published address is
/// one this emulator answers at ([`Environment::endpoint_url`]) — so nothing here
/// hands a client a name it would have to resolve.
pub fn load_balancer_host(zone: &str, region: &str, load_balancer_name: &str) -> String {
    format!(
        "{}.{}.{LOAD_BALANCER_SEGMENT}.{zone}",
        addressing::dns_label(load_balancer_name),
        published_region(region)
    )
}

/// The Region as a published name carries it: the label the Region grammar admits,
/// and this service's default Region for a value that is no Region label at all —
/// the same reading the stored names are compared by
/// ([`super::environment_serving_cname_prefix`]), so a request's Region and a
/// stored name cannot disagree about which Region the name sits in.
fn published_region(region: &str) -> &str {
    ::service_common::arn::region_label(region).unwrap_or(DEFAULT_REGION)
}

/// What a published HOST names: one of the two addresses an environment publishes,
/// taken apart into the parts that identify it.
///
/// The two are different questions. A NAME is answered by whichever environment
/// CARRIES it now — the point of `SwapEnvironmentCNAMEs`, where the names move and
/// the environments do not — and a load balancer's host by the environment that
/// load balancer fronts, which no swap moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublishedHost<'r> {
    /// The name the CNAME prefix `cname_prefix` forms in `region`
    /// ([`fully_qualified_cname`]).
    Name {
        region: &'r str,
        cname_prefix: &'r str,
    },
    /// The host of the load balancer `load_balancer` of an environment in `region`
    /// ([`load_balancer_host`]).
    LoadBalancer {
        region: &'r str,
        load_balancer: &'r str,
    },
}

/// What the host `host` names, or `None` for a host that is no published address
/// of this service.
///
/// The reading of the names above, anchored at the END: the label of the SERVICE
/// the name belongs to — this service's own for a CNAME, the load-balancing
/// service's for a load balancer — with the domain the name sits in behind it
/// (which carries at least one label of its own, since a name is a name only with
/// a domain under it), the Region in front of it, and the resource the name is
/// ABOUT as the leading label: the CNAME prefix, or the load balancer.
///
/// Anchored that way because an environment's own `CNAME` carries one label the
/// name its prefix reserves does not — that environment's own sub-domain
/// ([`environment_cname`]) — and both names name the same prefix in the same
/// Region, so both read back the same and the plane serves either. Nothing else
/// may sit between the two: a host carrying more labels than that names no
/// published address of this service.
///
/// Any userinfo, the port and a trailing root dot are not part of the name and are
/// dropped first, and the service label is compared ignoring case, the way DNS
/// compares names. The DOMAIN behind that label is not compared at all: what
/// identifies the environment is the leading labels, so a client that pointed a
/// name of its own at this emulator is served the same request.
pub fn published_host(host: &str) -> Option<PublishedHost<'_>> {
    let named = addressing::host_only(host).trim_end_matches('.');
    let labels: Vec<&str> = named.split('.').collect();
    if labels.iter().any(|label| label.is_empty()) {
        return None;
    }
    // The service's label sits at least two labels in (the resource and its
    // Region) and at least one label out (the domain), and the environment's own
    // sub-domain is the ONE optional label between the resource and the Region.
    let (kind, region) = [3usize, 2]
        .into_iter()
        .filter(|at| at + 1 < labels.len())
        .find_map(|at| {
            let kind = labels.get(at).copied().and_then(kind_of)?;
            let region = labels.get(at - 1).copied()?;
            Some((kind, region))
        })?;
    let resource = labels.first().copied()?;
    Some(match kind {
        PublishedService::Environment => PublishedHost::Name {
            region,
            cname_prefix: resource,
        },
        PublishedService::LoadBalancer => PublishedHost::LoadBalancer {
            region,
            load_balancer: resource,
        },
    })
}

/// WHICH service a label in a published host names, and `None` for a label that
/// names neither.
fn kind_of(label: &str) -> Option<PublishedService> {
    if label.eq_ignore_ascii_case(DATA_PLANE_SEGMENT) {
        return Some(PublishedService::Environment);
    }
    label
        .eq_ignore_ascii_case(LOAD_BALANCER_SEGMENT)
        .then_some(PublishedService::LoadBalancer)
}

/// The service a published host's own label names ([`kind_of`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PublishedService {
    /// This service, which assigns an environment its CNAME.
    Environment,
    /// Elastic Load Balancing, which names the load balancer in front of one.
    LoadBalancer,
}

impl Environment {
    /// `EnvironmentDescription$EndpointURL` — "for load-balanced, autoscaling
    /// environments, the URL to the LoadBalancer. For single-instance
    /// environments, the IP address of the instance".
    ///
    /// This environment's OWN address: the socket the environment plane is served
    /// on, then the path keyed by this environment's `EnvironmentId`
    /// ([`super::environment_own_plane_path`]). What sits in FRONT of the
    /// application — the load balancer its stored inventory holds
    /// ([`EnvironmentResources::load_balancer`], which follows the tier and the
    /// `EnvironmentType` option it was launched or reconfigured with), or its
    /// single instance — is what `DescribeEnvironmentResources` reports; the
    /// address a client DIALS to reach that application is this one, and it is an
    /// address this emulator answers at rather than a name nothing resolves.
    ///
    /// Keyed by the id, so no `SwapEnvironmentCNAMEs` moves it: an environment's
    /// own address goes on reaching its own application while the NAMES trade
    /// places, which is what distinguishes a CNAME cut-over from a redeploy. Two
    /// reads of one environment report one address.
    pub fn endpoint_url(&self) -> Option<String> {
        Some(format!(
            "{}{}",
            self.plane_authority,
            environment_own_plane_path(published_region(&self.region), &self.environment_id)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a published address is an address THIS EMULATOR ANSWERS AT — the
    /// `host:port` the environment plane is served on, then the path naming the
    /// CNAME prefix and the Region the environment carries — and it reads back as
    /// that prefix in that Region.
    #[test]
    fn a_published_address_is_one_this_emulator_answers_at() {
        // The rows span what the minting generalises over: the authority the
        // plane landed on, the Region, the length and case of the prefix, and a
        // Region no Region label admits.
        let rows: &[(&str, &str, &str, &str)] = &[
            ("a name", "127.0.0.1:34567", "us-west-2", "published-name"),
            (
                "another region",
                "127.0.0.1:34567",
                "eu-central-1",
                "published-name",
            ),
            (
                "a region whose name has three parts",
                "127.0.0.1:1",
                "ap-southeast-2",
                "published-name",
            ),
            (
                "another authority",
                "localhost:9297",
                "us-west-2",
                "published-name",
            ),
            ("the shortest prefix", "127.0.0.1:34567", "us-west-2", "abcd"),
            (
                "a mixed-case prefix",
                "127.0.0.1:34567",
                "us-west-2",
                "Published-NAME",
            ),
            (
                "a region that is no region label",
                "127.0.0.1:34567",
                "us-west-2/../another",
                "published-name",
            ),
            // A prefix carrying the delimiters that would move the authority or
            // the path of the address this value IS.
            (
                "a prefix carrying an authority delimiter",
                "127.0.0.1:34567",
                "us-west-2",
                "evil.example:8080/x",
            ),
        ];
        for (case, authority, region, prefix) in rows {
            // The name the prefix forms in Elastic Beanstalk's own zone, which the
            // service REPORTS ON rather than hands out as an address.
            let reported = fully_qualified_cname(region, prefix);
            assert!(
                reported.ends_with(&format!(".{CNAME_ZONE}")),
                "case {case:?}: expected the reported name in the service's own zone, got \
                 {reported:?}"
            );
            assert_eq!(
                reported,
                format!("{prefix}.{}.{CNAME_ZONE}", published_region(region)),
                "case {case:?}: expected the prefix and the Region ahead of the service's own \
                 zone"
            );
            // And the ADDRESS, which is the socket this emulator answers the
            // environment's traffic on: it STARTS at that authority, so a client
            // that dials it reaches this process.
            let cname = environment_cname(authority, region, prefix);
            assert!(
                cname.starts_with(&format!("{authority}/")),
                "case {case:?}: expected an address at the plane's own authority {authority:?}, \
                 got {cname:?}"
            );
            // No delimiter a request's value carried reaches the authority: the
            // prefix is folded into one DNS label first, so the published address
            // still names this emulator's socket.
            let path = &cname[authority.len()..];
            assert_eq!(
                addressed_environment_path(path),
                Some((
                    AddressedEnvironment::Name {
                        region: published_region(region),
                        cname_prefix: addressing::dns_label(prefix).as_str(),
                    },
                    "/"
                )),
                "case {case:?}: expected {path:?} to address the prefix in its Region"
            );
            // Which is the one reading the store answers a request to that
            // address by, and the documented route back to the prefix.
            assert_eq!(
                environment_address_parts(&cname),
                Some((
                    published_region(region),
                    addressing::dns_label(prefix).as_str()
                )),
                "case {case:?}: expected the Region and the prefix to read back, got {cname:?}"
            );
        }
    }

    /// RULE: an environment's OWN address is keyed by its `EnvironmentId`, so it
    /// is never read as the published name of a prefix — which is what keeps it
    /// where it is when a swap moves the names.
    #[test]
    fn an_environments_own_address_is_keyed_by_its_id() {
        let rows: &[(&str, &str, &str)] = &[
            ("an environment of this Region", "us-west-2", "e-abcdef1234"),
            ("an environment of another Region", "eu-central-1", "e-0000000001"),
        ];
        for (case, region, environment_id) in rows {
            let own = environment_own_plane_path(region, environment_id);
            assert_eq!(
                addressed_environment_path(&own),
                Some((
                    AddressedEnvironment::OwnAddress {
                        region,
                        environment_id,
                    },
                    "/"
                )),
                "case {case:?}: expected {own:?} to address the environment itself"
            );
            assert_eq!(
                environment_address_parts(&format!("127.0.0.1:34567{own}")),
                None,
                "case {case:?}: expected an own address to name no CNAME prefix, got {own:?}"
            );
        }
    }

    /// RULE: the host of an environment's LOAD BALANCER, as Amazon Web Services
    /// publishes one, reads back as that load balancer in that Region — which is
    /// how a client that resolved such a name to this emulator is served the
    /// environment it fronts ([`super::environment_behind_load_balancer`]). No
    /// member hands this name out: the address a client is given is one this
    /// emulator answers at ([`Environment::endpoint_url`]).
    #[test]
    fn a_load_balancers_host_reads_back_as_that_load_balancer() {
        // The rows span what the form generalises over: the zone the name sits in,
        // the Region, and the case and delimiters of the load balancer's own name.
        let rows: &[(&str, &str, &str, &str, &str)] = &[
            (
                "a load balancer of this Region",
                "localhost",
                "us-west-2",
                "awseb-e-abcdef-stack-AWSEBLoadBalancer-XYZ",
                "awseb-e-abcdef-stack-awsebloadbalancer-xyz",
            ),
            (
                "a load balancer of another Region",
                "emulator.test",
                "eu-central-1",
                "AWSEBLoadBalancer-Xyz",
                "awsebloadbalancer-xyz",
            ),
            (
                "a name carrying the delimiters of an authority",
                "localhost",
                "us-west-2",
                "evil.example:8080/x",
                &::service_common::data_plane_addressing::dns_label("evil.example:8080/x"),
            ),
        ];
        for (case, zone, region, load_balancer_name, label) in rows {
            let host = load_balancer_host(zone, region, load_balancer_name);
            assert!(
                host.ends_with(&format!(".{LOAD_BALANCER_SEGMENT}.{zone}")),
                "case {case:?}: expected the load-balancing service's label in {zone:?}, got \
                 {host:?}"
            );
            assert_eq!(
                published_host(&host),
                Some(PublishedHost::LoadBalancer {
                    region: published_region(region),
                    load_balancer: label,
                }),
                "case {case:?}: expected {host:?} to read back as that load balancer"
            );
        }
    }

    /// RULE: a host that is no published address of this service reads back as
    /// none — whatever it is shaped like.
    #[test]
    fn a_host_that_names_no_published_address_reads_back_as_none() {
        // The rows span the ways a host misses the form: another service's label,
        // too few labels, an empty label, an address literal, and the emulator's
        // own endpoint.
        let rows: &[(&str, &str)] = &[
            ("another service's name", "queue.us-west-2.sqs.localhost"),
            ("no domain under the name", "published-name.us-west-2.elasticbeanstalk"),
            ("no service label", "published-name.us-west-2"),
            ("an empty leading label", ".us-west-2.elasticbeanstalk.localhost"),
            ("an address literal", "127.0.0.1"),
            ("an address literal with a port", "127.0.0.1:9297"),
            ("the emulator's own endpoint", "localhost"),
            ("nothing at all", ""),
            // This service's own API endpoint, which is no environment's address:
            // its leading label is the service's own.
            (
                "the service's regional endpoint",
                "elasticbeanstalk.us-west-2.amazonaws.com",
            ),
            // More labels than a published name carries between its prefix and
            // its Region.
            (
                "a name carrying more than one sub-domain",
                "published-name.eba-abcdef12.extra.us-west-2.elasticbeanstalk.com",
            ),
        ];
        for (case, host) in rows {
            let read = published_host(host);
            assert!(
                read.is_none(),
                "case {case:?}: expected {host:?} to name no published address, got {read:?}"
            );
        }
    }

    /// RULE: the port a client dialled is not part of the name, and neither is a
    /// trailing root dot or the case a client wrote the service label in.
    #[test]
    fn a_published_host_is_read_the_way_dns_compares_names() {
        let expected = PublishedHost::Name {
            region: "us-west-2",
            cname_prefix: "published-name",
        };
        for host in [
            "published-name.us-west-2.elasticbeanstalk.com",
            "published-name.us-west-2.elasticbeanstalk.com:8080",
            "published-name.us-west-2.elasticbeanstalk.com.",
            "published-name.us-west-2.ElasticBeanstalk.com",
            "published-name.us-west-2.elasticbeanstalk.localhost",
            "published-name.eba-abcdef12.us-west-2.elasticbeanstalk.com",
            "published-name.eba-abcdef12.us-west-2.elasticbeanstalk.com:8080",
        ] {
            assert_eq!(
                published_host(host),
                Some(expected),
                "case {host:?}: expected the same published name"
            );
        }
    }
}
