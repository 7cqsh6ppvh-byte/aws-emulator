// SPDX-License-Identifier: CC0-1.0

//! The addresses an environment PUBLISHES, and the reading of a host built from
//! one of them.
//!
//! `EnvironmentDescription$CNAME` is "the URL to the CNAME for this environment"
//! and `EndpointURL` is "for load-balanced, autoscaling environments, the URL to
//! the LoadBalancer. For single-instance environments, the IP address of the
//! instance" (`smithy_query(query="operation", operation="DescribeEnvironments")`).
//! Both are HOST IDENTITIES — a DNS name, or an address — and nothing else: the
//! first targets `DNSCname` and the second is documented as a load balancer's host
//! or an instance's IP, so neither carries a scheme, a port or a path. What a
//! client does with one is resolve it, write it into a DNS record or a
//! certificate, state it as a request's `Host`, point a health check at it, or
//! split the first label off the CNAME and hand it back to `CheckDNSAvailability`
//! ("the fully qualified CNAME to reserve when CreateEnvironment is called with
//! the provided prefix").
//!
//! So each of the two is published in the form the service publishes it in:
//!
//! * the CNAME is the NAME the environment's CNAME PREFIX forms in its Region,
//!   with the sub-domain its account publishes there between the prefix and the
//!   Region ([`environment_cname`]) — in the same zone this service REPORTS a
//!   prefix's name in ([`fully_qualified_cname`],
//!   `CheckDNSAvailability$FullyQualifiedCNAME`), so the name a caller is told a
//!   prefix reserves and the name the environment that took it publishes do not
//!   contradict each other. A `SwapEnvironmentCNAMEs` moves these whole names
//!   between two environments, which is what makes the other environment's
//!   application answer at one;
//! * the `EndpointURL` is the address of what answers BEHIND that name
//!   ([`Environment::endpoint_url`]): the host of the load balancer the
//!   environment's own inventory holds ([`load_balancer_host`]) for a
//!   load-balanced environment, and the address of its instance
//!   ([`instance_address`]) for one with no load balancer in front of it — exactly
//!   the two the member documents. It belongs to the ENVIRONMENT, so no swap of
//!   the names moves it: each environment's own address goes on reaching its own
//!   application.
//!
//! WHERE this emulator answers that traffic is a different question, and no
//! published member carries it: the environment plane is served on a socket of the
//! emulator's own ([`super::environment_plane_endpoint`]), and a request arriving
//! there is served the environment named by the published host it STATES
//! ([`published_host`] — the name a CNAME prefix carries, the host of a load
//! balancer, or an instance's own address) or by the plane PATH it addressed
//! ([`super::environment_plane_path`]). That port and that path are this
//! emulator's own routing detail and stay out of the members AWS publishes a name
//! in.

use super::*;

use ::service_common::data_plane_addressing as addressing;

/// The DNS label naming the load-balancing service in the host a load balancer is
/// published under, as Amazon Web Services publishes one
/// (`<load balancer>.<region>.elb.<domain>`).
pub const LOAD_BALANCER_SEGMENT: &str = "elb";

/// WHERE this emulator answers an environment's traffic: the `host:port` the
/// environment plane is served on.
///
/// Resolved once per launching call ([`published_addressing`]), which is what OPENS
/// that socket, so the name an environment publishes is answerable from the moment
/// the launch that took it returns. It is routing detail of this emulator's own and
/// is published in no member: a name and an address carry no port (see the module
/// docs).
#[derive(Debug, Clone)]
pub struct PublishedAddressing {
    /// The `host:port` the environment plane answers at
    /// ([`super::environment_plane_authority`]).
    pub plane_authority: String,
}

/// Open the socket the environment plane is served on, if this is the first call
/// that needed it, and answer where it is served
/// ([`super::environment_plane_authority`]).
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
/// The ONE zone this service's own names sit in: the name
/// `CheckDNSAvailability` reports a prefix would reserve
/// ([`fully_qualified_cname`]) and the name the environment that took that prefix
/// publishes ([`environment_cname`]) are both in it, so a client that read the
/// first and then the second is not told the prefix reserves a name in one zone
/// and published in another.
pub const CNAME_ZONE: &str = "elasticbeanstalk.com";

/// The label an environment's own generated sub-domain carries, ahead of the
/// server-assigned body that distinguishes it: `eba-<body>`, the sub-domain
/// Elastic Beanstalk publishes an environment's CNAME under, between its CNAME
/// prefix and its Region ([`environment_cname`]).
pub const ENVIRONMENT_SUB_DOMAIN_PREFIX: &str = "eba-";

/// How many characters the body of that sub-domain label carries.
pub const ENVIRONMENT_SUB_DOMAIN_BODY_LENGTH: usize = 8;

/// The SUB-DOMAIN label the environments of this account publish their CNAMEs
/// under in `region`: `eba-<body>`, one label of the name
/// ([`environment_cname`]).
///
/// Server-assigned and OPAQUE — nothing of the request is in it and nothing may
/// authenticate on it — and the ACCOUNT's in its Region rather than one
/// environment's: every environment an account launches in a Region publishes its
/// name under the one sub-domain that account holds there, so two environments of
/// one account differ in their CNAME PREFIX and in nothing else, and the same
/// prefix in two Regions forms two names.
///
/// Derived from the account and the Region, so the label is the same on every read
/// and for every environment of that pair, and mixed from the digest the workspace
/// mints a server-assigned id with (`::service_common::minted_base36`), lower-cased
/// because a DNS name is written in lower case.
pub fn environment_sub_domain(region: &str) -> String {
    format!(
        "{ENVIRONMENT_SUB_DOMAIN_PREFIX}{}",
        ::service_common::minted_base36(
            &format!(
                "{}:{}",
                ::engine::emulator_account_id(),
                published_region(region)
            ),
            ENVIRONMENT_SUB_DOMAIN_BODY_LENGTH
        )
        .to_ascii_lowercase()
    )
}

/// The fully qualified DNS NAME the CNAME prefix `cname_prefix` forms in `region` —
/// what `CheckDNSAvailability$FullyQualifiedCNAME` reports, "the fully qualified
/// CNAME to reserve when CreateEnvironment is called with the provided prefix".
///
/// A NAME the report is ABOUT, in the zone Elastic Beanstalk publishes its
/// environments' names in ([`CNAME_ZONE`]): what a caller does with it is read
/// `Available` beside it and then create an environment under that prefix. The
/// name that environment then publishes carries the sub-domain its account
/// publishes in that Region between the prefix and the Region
/// ([`environment_cname`]), which is the one difference between the two values: a
/// report about a prefix is about the prefix alone.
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

/// The NAME an ENVIRONMENT publishes as its `CNAME`, "the URL to the CNAME for
/// this environment": the CNAME PREFIX it holds, the sub-domain its account
/// publishes in that Region ([`environment_sub_domain`]), its Region, and the zone
/// this service's names sit in ([`CNAME_ZONE`]) —
/// `<prefix>.<sub-domain>.<region>.<zone>`.
///
/// A fully qualified DNS name and nothing else: no scheme, no port and no path,
/// because a name is what a client RESOLVES, writes into a DNS record or a
/// certificate, and states as a request's `Host` — none of which a port or a path
/// can appear in. WHERE this emulator answers the traffic sent to it is the
/// socket the plane is served on, which is not part of the name (see the module
/// docs).
///
/// The PREFIX is the first label, which is the documented route back to it: a
/// client splits the first dot-label off the published name and hands it to
/// `CheckDNSAvailability`, and the name reads back as that prefix in that Region
/// ([`super::environment_address_parts`],
/// [`super::environment_serving_cname_prefix`]). It is folded into one DNS label
/// ([`addressing::dns_label`]) first, since a `.`, a `:` or a `/` in it would add
/// a label, a port or a path to the name — a caller-supplied prefix, or an
/// `EnvironmentName` the generated prefix is derived from, cannot make the
/// published name name a host of the caller's choosing. DNS compares labels
/// case-insensitively and this store does too, so the folded label still names the
/// prefix the environment holds and `CheckDNSAvailability` still reports it taken.
///
/// A `SwapEnvironmentCNAMEs` exchanges these whole names between two
/// environments: what moves is the name, and a request to it is served by the
/// environment carrying that name now.
pub fn environment_cname(region: &str, cname_prefix: &str, sub_domain: &str) -> String {
    format!(
        "{}.{sub_domain}.{}.{CNAME_ZONE}",
        addressing::dns_label(cname_prefix),
        published_region(region)
    )
}

/// The DNS zone Amazon Web Services publishes a load balancer's own host under,
/// behind the load-balancing service's label: `<load balancer>.<region>.elb.<zone>`
/// ([`load_balancer_host`]).
pub const LOAD_BALANCER_ZONE: &str = "amazonaws.com";

/// The DNS name of the load balancer `load_balancer_name` of an environment in
/// `region`, as Amazon Web Services publishes one
/// (`<load balancer>.<region>.elb.<domain>`).
///
/// What a load-balanced environment publishes as its `EndpointURL` — "the URL to
/// the LoadBalancer" ([`Environment::endpoint_url`]) — and the form
/// [`published_host`] reads a load balancer's host back in, so a request stating
/// one is served the environment that load balancer fronts: the load balancer's
/// own name as one DNS label ([`addressing::dns_label`]), then the Region and the
/// load-balancing service's label under `zone`.
pub fn load_balancer_host(zone: &str, region: &str, load_balancer_name: &str) -> String {
    format!(
        "{}.{}.{LOAD_BALANCER_SEGMENT}.{zone}",
        addressing::dns_label(load_balancer_name),
        published_region(region)
    )
}

/// The IP ADDRESS of the Amazon EC2 instance `instance_id` — what a
/// single-instance environment publishes as its `EndpointURL`, "the IP address of
/// the instance" ([`Environment::endpoint_url`]).
///
/// An address of the machine THIS EMULATOR RUNS ON, because the instance whose
/// address this is runs the environment's application inside this process: it is
/// drawn from the loopback range (`127.0.0.0/8`, the interface the core binds its
/// listeners on), never from a range Amazon Web Services or anybody else answers
/// on. No octet is zero, so the address is a host address of that range and never
/// the one a client reaches this emulator's own endpoint at.
///
/// Derived from the instance's own id, so the instance keeps one address however
/// often it is read and two instances have two — which is what lets a request
/// stating one be served the environment running it ([`published_host`],
/// [`environment_at_instance_address`]). A replacement of the instances gives each
/// new instance its own id and so its own address, exactly as a replaced instance
/// comes up on a new one.
pub fn instance_address(instance_id: &str) -> String {
    use ::sha2::{Digest as _, Sha256};

    let digest = Sha256::digest(instance_id.as_bytes());
    // A host octet of the range: 1..=254, so no octet is the network's or the
    // broadcast's and none of them is zero.
    let octet = |at: usize| 1 + u32::from(digest[at]) % 254;
    format!("127.{}.{}.{}", octet(0), octet(1), octet(2))
}

/// The Region as a published name carries it: the label the Region grammar admits,
/// and this service's default Region for a value that is no Region label at all —
/// the same reading the stored names are compared by
/// ([`super::environment_serving_cname_prefix`]), so a request's Region and a
/// stored name cannot disagree about which Region the name sits in.
fn published_region(region: &str) -> &str {
    ::service_common::arn::region_label(region).unwrap_or(DEFAULT_REGION)
}

/// What a published HOST names: one of the addresses an environment publishes,
/// taken apart into the parts that identify it.
///
/// They are different questions. A NAME is answered by whichever environment
/// CARRIES it now — the point of `SwapEnvironmentCNAMEs`, where the names move and
/// the environments do not — a load balancer's host by the environment that load
/// balancer fronts, and an instance's address by the environment running that
/// instance; neither of the last two is moved by a swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublishedHost<'r> {
    /// The name the CNAME prefix `cname_prefix` forms in `region`
    /// ([`fully_qualified_cname`], [`environment_cname`]).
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
    /// The ADDRESS of an environment's own instance ([`instance_address`]), which
    /// is an address literal and so names neither a Region nor a service.
    Instance { address: &'r str },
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
/// name that prefix reserves does not — the sub-domain its account publishes in
/// that Region ([`environment_cname`]) — and both names name the same prefix in
/// the same Region, so both read back the same and the plane serves either.
/// Nothing else may sit between the two: a host carrying more labels than that
/// names no published address of this service.
///
/// Any userinfo, the port and a trailing root dot are not part of the name and are
/// dropped first, and the service label is compared ignoring case, the way DNS
/// compares names. The DOMAIN behind that label is not compared at all: what
/// identifies the environment is the leading labels, so a client that pointed a
/// name of its own at this emulator is served the same request.
///
/// A host that is an ADDRESS LITERAL rather than a name names an INSTANCE: the
/// address an environment publishes for its own instance is such a literal, and a
/// literal has neither a service label nor a Region to read.
pub fn published_host(host: &str) -> Option<PublishedHost<'_>> {
    let named = addressing::host_only(host).trim_end_matches('.');
    if named.parse::<::std::net::IpAddr>().is_ok() {
        return Some(PublishedHost::Instance { address: named });
    }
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
    /// The address of WHAT ANSWERS BEHIND this environment's name, read off the
    /// inventory the environment is made of
    /// ([`EnvironmentResources`], which `DescribeEnvironmentResources` reports):
    /// the host of its load balancer ([`load_balancer_host`]) where it has one —
    /// which follows the tier and the `EnvironmentType` option it was launched or
    /// reconfigured with — and otherwise the address of the instance running its
    /// application ([`instance_address`]). Exactly the two cases the member
    /// documents, and the one the environment is in is the one its own stored
    /// resources put it in.
    ///
    /// A host identity and nothing else: no scheme, no port and no path.
    ///
    /// The environment's OWN, so no `SwapEnvironmentCNAMEs` moves it: the NAMES
    /// trade places and what answers behind each stays where it is, which is what
    /// distinguishes a CNAME cut-over from a redeploy. `None` for an environment
    /// that holds no resources at all — one the clock has terminated
    /// ("Terminated: Environment is not running"), which has neither a load
    /// balancer nor an instance left to name.
    pub fn endpoint_url(&self) -> Option<String> {
        let resources = self.resources.as_ref()?;
        if let Some(load_balancer) = resources.load_balancer.as_deref() {
            return Some(load_balancer_host(
                LOAD_BALANCER_ZONE,
                &self.region,
                load_balancer,
            ));
        }
        resources.instances.first().map(|instance| instance_address(instance))
    }
}

/// The live environment in `store` whose own instance answers at the address
/// `address` — the one a request stating an environment's published `EndpointURL`
/// is served by, where that environment has no load balancer in front of it
/// ([`instance_address`]).
///
/// The environment's own address, not a name: a `SwapEnvironmentCNAMEs` moves the
/// NAMES and moves neither environment, so an instance goes on answering for the
/// environment running it — the same question [`super::environment_behind_load_balancer`]
/// answers for a load balancer's host. Compared against the address the
/// environment's own stored inventory mints, so nothing but an instance this
/// service provisioned answers here, and an address literal names no Region, so
/// every live environment of the store is asked.
pub fn environment_at_instance_address<'store>(
    store: &'store ComAmazonawsElasticbeanstalkAwselasticbeanstalkserviceState,
    address: &str,
) -> Option<&'store Environment> {
    store.environments.values().find(|environment| {
        !environment.is_terminated()
            && environment
                .resources
                .as_ref()
                .is_some_and(|resources| {
                    resources.load_balancer.is_none()
                        && resources
                            .instances
                            .iter()
                            .any(|instance| instance_address(instance) == address)
                })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the name an environment publishes as its `CNAME` is a fully
    /// qualified DNS name — the CNAME prefix it holds, its own generated
    /// sub-domain, its Region and the zone this service's names sit in — carrying
    /// no scheme, no port and no path, and it reads back as that prefix in that
    /// Region.
    #[test]
    fn a_published_cname_is_the_dns_name_the_prefix_forms() {
        // The rows span what the minting generalises over: the Region, the length
        // and case of the prefix, a Region no Region label admits, and a prefix
        // carrying the delimiters a name cannot hold.
        let rows: &[(&str, &str, &str)] = &[
            ("a name", "us-west-2", "published-name"),
            ("another region", "eu-central-1", "published-name"),
            (
                "a region whose name has three parts",
                "ap-southeast-2",
                "published-name",
            ),
            ("the shortest prefix", "us-west-2", "abcd"),
            ("the longest prefix", "us-west-2", &"q".repeat(63)),
            ("a mixed-case prefix", "us-west-2", "Published-NAME"),
            (
                "a region that is no region label",
                "us-west-2/../another",
                "published-name",
            ),
            // A prefix carrying the delimiters that would add a label, a port or
            // a path to the name this value IS.
            (
                "a prefix carrying an authority delimiter",
                "us-west-2",
                "evil.example:8080/x",
            ),
        ];
        for (case, region, prefix) in rows {
            // The name the prefix forms in Elastic Beanstalk's own zone, which the
            // service REPORTS a prefix would reserve.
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
            // And the name the ENVIRONMENT publishes, which carries the
            // sub-domain its account publishes in that Region between the prefix
            // and the Region.
            let sub_domain = environment_sub_domain(region);
            let cname = environment_cname(region, prefix, &sub_domain);
            let label = addressing::dns_label(prefix);
            assert_eq!(
                cname,
                format!(
                    "{label}.{sub_domain}.{}.{CNAME_ZONE}",
                    published_region(region)
                ),
                "case {case:?}: expected the prefix, the sub-domain, the Region and the zone"
            );
            // A name and nothing else: no delimiter a request's value carried
            // reaches it, so a prefix cannot add a label, a port or a path.
            assert!(
                !cname.contains(':') && !cname.contains('/'),
                "case {case:?}: a published name carries no port and no path, got {cname:?}"
            );
            assert_eq!(
                cname.split('.').count(),
                4 + CNAME_ZONE.split('.').count() - 1,
                "case {case:?}: expected the prefix, the sub-domain, the Region and the zone's \
                 own labels, got {cname:?}"
            );
            // Which is the one reading the store answers a request to that name
            // by, and the documented route back to the prefix.
            assert_eq!(
                environment_address_parts(&cname),
                Some((published_region(region), label.as_str())),
                "case {case:?}: expected the Region and the prefix to read back, got {cname:?}"
            );
        }
    }

    /// RULE: the sub-domain label an environment publishes its name under is the
    /// ACCOUNT's in that Region — one label of the form `eba-<body>`, the same on
    /// every read and for every environment of that pair, and another Region's is
    /// its own.
    #[test]
    fn an_environments_sub_domain_is_its_accounts_one_label() {
        let regions = ["us-west-2", "eu-central-1", "ap-southeast-2"];
        let mut minted: Vec<String> = Vec::new();
        for region in regions {
            let label = environment_sub_domain(region);
            assert_eq!(
                label,
                environment_sub_domain(region),
                "case {region:?}: expected one sub-domain however often it is read"
            );
            assert_eq!(
                label,
                addressing::dns_label(&label),
                "case {region:?}: expected one DNS label, got {label:?}"
            );
            assert_eq!(
                label.len(),
                ENVIRONMENT_SUB_DOMAIN_PREFIX.len() + ENVIRONMENT_SUB_DOMAIN_BODY_LENGTH,
                "case {region:?}: expected the published form `eba-<body>`, got {label:?}"
            );
            assert!(
                label.starts_with(ENVIRONMENT_SUB_DOMAIN_PREFIX),
                "case {region:?}: expected the published form `eba-<body>`, got {label:?}"
            );
            minted.push(label);
        }
        let distinct: ::std::collections::BTreeSet<&String> = minted.iter().collect();
        assert_eq!(
            distinct.len(),
            minted.len(),
            "expected one sub-domain per Region of the account, got {minted:?}"
        );
    }

    /// RULE: the address an environment publishes for its own INSTANCE is an
    /// address of the machine this emulator runs on — a host address of the
    /// loopback range — one per instance, and it reads back as that instance's
    /// address rather than as a name.
    #[test]
    fn an_instances_address_is_one_of_this_machines() {
        let instances = ["i-0123456789abcdef0", "i-00000000000000001", "i-abcdef"];
        let mut minted: Vec<String> = Vec::new();
        for instance in instances {
            let address = instance_address(instance);
            assert_eq!(
                address,
                instance_address(instance),
                "case {instance:?}: expected one address however often it is read"
            );
            let parsed: ::std::net::IpAddr = address.parse().unwrap_or_else(|_| {
                panic!("case {instance:?}: expected an IP address, got {address:?}")
            });
            assert!(
                parsed.is_loopback(),
                "case {instance:?}: expected an address of this machine, got {address:?}"
            );
            assert!(
                !address.contains(':') && !address.contains('/'),
                "case {instance:?}: an address carries no port and no path, got {address:?}"
            );
            assert_eq!(
                published_host(&address),
                Some(PublishedHost::Instance {
                    address: address.as_str()
                }),
                "case {instance:?}: expected {address:?} to read back as that instance's address"
            );
            minted.push(address);
        }
        let distinct: ::std::collections::BTreeSet<&String> = minted.iter().collect();
        assert_eq!(
            distinct.len(),
            minted.len(),
            "expected one address per instance, got {minted:?}"
        );
    }

    /// RULE: the plane PATH that addresses an environment ITSELF is keyed by its
    /// `EnvironmentId`, so it is never read as the published name of a prefix —
    /// which is what keeps a request to it reaching its own environment when a
    /// swap moves the names.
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
    /// what a load-balanced environment publishes as its `EndpointURL`
    /// ([`Environment::endpoint_url`]) and how a request stating it is served the
    /// environment it fronts ([`super::environment_behind_load_balancer`]).
    #[test]
    fn a_load_balancers_host_reads_back_as_that_load_balancer() {
        // The rows span what the form generalises over: the zone the name sits in,
        // the Region, and the case and delimiters of the load balancer's own name.
        let rows: &[(&str, &str, &str, &str, &str)] = &[
            (
                "a load balancer of this Region",
                LOAD_BALANCER_ZONE,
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
        // too few labels, an empty label, and the emulator's own endpoint by name.
        let rows: &[(&str, &str)] = &[
            ("another service's name", "queue.us-west-2.sqs.localhost"),
            ("no domain under the name", "published-name.us-west-2.elasticbeanstalk"),
            ("no service label", "published-name.us-west-2"),
            ("an empty leading label", ".us-west-2.elasticbeanstalk.localhost"),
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
