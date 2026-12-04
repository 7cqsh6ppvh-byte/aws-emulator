// SPDX-License-Identifier: CC0-1.0

//! The DNS of one cluster: the Service its pods resolve names through, the resolver
//! configuration their containers are given, and what a lookup from inside a pod answers.
//!
//! # The rule this module implements
//!
//! A pod resolves names through the cluster's own DNS. The kubelet writes the resolver
//! configuration into every container it creates, and for the policy a pod that names none
//! is defaulted to — `dnsPolicy` "ClusterFirst", the default, where queries go to the
//! cluster's DNS service — that configuration names the DNS service's address as the
//! nameserver, the namespace's own search domains (`<namespace>.svc.<cluster domain>`,
//! `svc.<cluster domain>` and the cluster domain itself, which is what lets a pod reach a
//! Service of its namespace by its bare name) and [`CLUSTER_DNS_NDOTS`], the threshold at
//! which a name is tried as written before it is completed with those domains. A pod whose
//! `dnsConfig` states nameservers, searches or options of its own has them merged into that
//! configuration, and one whose policy is "None" is configured out of `dnsConfig` alone.
//!
//! What that DNS answers is the cluster's own objects. A Service is reachable in the cluster
//! as `<service>.<namespace>.svc.<cluster domain>`: a Service holding a `clusterIP` resolves
//! to that address, a HEADLESS one — which "does not get a cluster IP" — resolves to the
//! addresses of the pods standing behind it ([`super::kubernetes_endpoints`]), and an
//! `ExternalName` Service is an alias of the name it names ("maps the Service to the contents
//! of the externalName field"). A name INSIDE the cluster domain that no object of the
//! cluster holds does not exist, which is what the DNS of that domain is authoritative to
//! say; a name outside it would be forwarded to a resolver upstream of the cluster, and this
//! emulator holds none, so such a query is answered the way a resolver that reached no
//! upstream answers rather than as a name that does not exist.
//!
//! # What is real here, and what is not claimed
//!
//! Every answer is read off the cluster's stored objects, and NOTHING HERE OPENS A SOCKET:
//! no query leaves this process, no name resolves because it looks like an address, and the
//! server a lookup names is only ever compared against the address the cluster's DNS service
//! holds. The lines a client writes about the TRANSPORT — how long a query took, how many
//! bytes came back — are not written at all: no packet was carried, so there is no
//! measurement to report.
//!
//! The lookup client is the one a container runs ([`LOOKUP_CLIENT`]), installed into the
//! session a pod's containers are performed in ([`super::kubernetes_container_run`]) beside
//! the resolver configuration itself, so a program that reads that file and a program that
//! resolves a name cannot disagree about which server answers.

use ::service_common::posix_shell_session::{
    command_base_name, EnvironmentPrograms, ProgramFiles, ProgramOutcome,
};

use super::kubernetes_endpoints::ready_addresses_behind;
use super::kubernetes_objects::ClusterObjects;
use super::kubernetes_services::ClusterAddress;
use super::*;

/// The DNS domain a cluster's own names live under, which is the domain Amazon EKS runs its
/// clusters' DNS under and the one the kubelet completes a pod's short names with.
pub const CLUSTER_DOMAIN: &str = "cluster.local";

/// The label a SERVICE's name sits under in that domain: a Service is reachable as
/// `<service>.<namespace>.svc.<cluster domain>`.
pub const SERVICE_SUBDOMAIN: &str = "svc";

/// The Service a cluster's pods resolve names through, as every cluster running the add-on
/// that serves cluster DNS holds it.
pub const DNS_SERVICE: &str = "kube-dns";

/// The add-on that serves a cluster's DNS: the Service above is the one ITS workload answers
/// at, so a cluster that does not run it has no cluster DNS Service.
pub const CLUSTER_DNS_ADDON: &str = "coredns";

/// Which address of the cluster's service block that Service holds: the tenth one, which is
/// the address Amazon EKS gives a cluster's DNS service (`10.100.0.10` for the default block,
/// `172.20.0.10` for a cluster whose block is the other published default).
pub const DNS_SERVICE_ADDRESS_INDEX: usize = 10;

/// The port DNS is served on, which the lookup client reports as the one it asked.
pub const DNS_PORT: i64 = 53;

/// The two ports the cluster's DNS Service answers on — the query port over each transport —
/// and the names they carry on that Service.
pub const DNS_SERVICE_PORTS: [(&str, &str); 2] = [("dns", "UDP"), ("dns-tcp", "TCP")];

/// The file the kubelet writes a container's resolver configuration into, which is where
/// every resolver in that container reads it.
pub const RESOLV_CONF_PATH: &str = "/etc/resolv.conf";

/// The `ndots` option the kubelet writes for a pod resolving through the cluster's DNS: a
/// name with fewer than this many dots is completed with the search domains before it is
/// tried as written, which is what lets `<service>` and `<service>.<namespace>` resolve.
pub const CLUSTER_DNS_NDOTS: usize = 5;

/// The program a container resolves a name with.
pub const LOOKUP_CLIENT: &str = "nslookup";

/// The `dnsPolicy` values that resolve through the CLUSTER's DNS: the default a pod naming
/// none is given, and the one a pod on the host's network asks for to keep cluster DNS.
const DNS_POLICY_CLUSTER_FIRST: &str = "ClusterFirst";
/// See [`DNS_POLICY_CLUSTER_FIRST`].
const DNS_POLICY_CLUSTER_FIRST_WITH_HOST_NET: &str = "ClusterFirstWithHostNet";
/// The `dnsPolicy` whose whole configuration is the pod's own `dnsConfig`.
const DNS_POLICY_NONE: &str = "None";

/// The status the lookup client exits with for a query that was answered, and the one it
/// exits with for a lookup that failed — "nslookup" reports a failure of its own as 1,
/// whatever the resolver gave for it.
const LOOKUP_ANSWERED: i32 = 0;
/// See [`LOOKUP_ANSWERED`].
const LOOKUP_FAILED: i32 = 1;

/// The response codes a lookup reports a name it got no address for under: the name does not
/// exist, which the cluster's DNS is authoritative to say inside its own domain, and the
/// query could not be answered at all, which is what a resolver that reached no server
/// upstream of the cluster reports.
const RESPONSE_NAME_ERROR: &str = "NXDOMAIN";
/// See [`RESPONSE_NAME_ERROR`].
const RESPONSE_SERVER_FAILURE: &str = "SERVFAIL";

/// The one line a client writes when nothing answered it at all, which is what a lookup
/// addressed to a server this emulator holds no DNS at comes to.
const NO_SERVERS_LINE: &str = ";; connection timed out; no servers could be reached";

/// How many addresses the DNS of this cluster answers ONE name with.
///
/// EMULATOR ceiling: a headless Service resolves to the addresses of every pod behind it, and
/// how many pods that is is a caller's to choose, so what one answer carries is bounded here.
const MAX_ADDRESSES_PER_NAME: usize = 16;

/// How many lines ONE invocation of the lookup client writes.
///
/// EMULATOR ceiling, on the PRODUCT the arguments and the records multiply out to: an
/// answered address is a block of output, so neither the invocation nor the records bound the
/// output on their own.
const MAX_OUTPUT_LINES_PER_LOOKUP: usize = 64;

/// How many ALIASES one lookup follows before it gives up, so a cluster whose
/// `ExternalName` Services name each other cannot make one query walk without end.
const MAX_ALIAS_HOPS: usize = 4;

/// How many nameservers and search domains a pod's own `dnsConfig` leaves the configuration
/// holding, and the highest `ndots` it may state.
///
/// The PUBLISHED limits Kubernetes holds a pod's DNS configuration to: "a maximum of 3 IP
/// addresses can be specified" for the nameservers, at most 32 search domains, and an
/// `ndots` between 1 and 15. They bound the lists a MANIFEST contributes, which is what one
/// pod could otherwise make every lookup of its containers walk.
const MAX_NAMESERVERS: usize = 3;
/// See [`MAX_NAMESERVERS`].
const MAX_SEARCH_DOMAINS: usize = 32;
/// See [`MAX_NAMESERVERS`].
const MAX_NDOTS: usize = 15;

/// The `-option=VALUE` settings of the lookup client that name the TYPE asked for, which are
/// four spellings of one setting.
const LOOKUP_TYPE_OPTIONS: &[&str] = &["-type", "-querytype", "-query", "-q"];

/// The types this DNS holds records of: the two ADDRESS types, since what a cluster's DNS
/// answers for a Service and for the pods behind it are addresses.
const ADDRESS_RECORD_TYPES: &[&str] = &["a", "aaaa"];

/// What the DNS of one cluster holds: the names it answers with addresses, and the names it
/// answers as aliases of another name.
///
/// A SNAPSHOT, read off the cluster's objects while the store is held and then carried to
/// where a container's program is performed — which happens with no store of this service
/// held ([`super::kubernetes_container_run`]).
#[derive(Debug, Clone, Default)]
pub struct ClusterDnsRecords {
    /// Each name this DNS answers, lowercased, with the addresses it answers it with.
    addresses: BTreeMap<String, Vec<String>>,
    /// Each name this DNS answers as an ALIAS, lowercased, with the name it is an alias of:
    /// an `ExternalName` Service, which "maps the Service to the contents of the externalName
    /// field".
    aliases: BTreeMap<String, String>,
}

impl ClusterDnsRecords {
    /// The records the DNS of the cluster `objects` holds: one name per Service of every
    /// namespace, answered as that Service's own address, as the addresses of the pods
    /// standing behind a headless one, or as an alias of the name an `ExternalName` Service
    /// names.
    #[must_use]
    pub fn of(objects: &ClusterObjects) -> Self {
        let mut held = Self::default();
        for (namespace, scope) in &objects.namespaces {
            for (name, service) in &scope.services {
                let fqdn =
                    format!("{name}.{namespace}.{SERVICE_SUBDOMAIN}.{CLUSTER_DOMAIN}")
                        .to_ascii_lowercase();
                match &service.address {
                    ClusterAddress::Allocated(address) => {
                        held.addresses.insert(fqdn, vec![address.to_string()]);
                    }
                    // A headless Service has no address of its own, so the name is
                    // answered with the addresses of the pods it selects.
                    ClusterAddress::Headless => {
                        let mut behind = ready_addresses_behind(service, &scope.pods);
                        behind.truncate(MAX_ADDRESSES_PER_NAME);
                        if !behind.is_empty() {
                            held.addresses.insert(fqdn, behind);
                        }
                    }
                    ClusterAddress::Unaddressed => {
                        if let Some(external) = service
                            .external_name
                            .as_deref()
                            .filter(|external| !external.is_empty())
                        {
                            held.aliases.insert(fqdn, external.to_ascii_lowercase());
                        }
                    }
                }
            }
        }
        held
    }

    /// The addresses this DNS answers the absolute name `name` with, following the aliases it
    /// holds, and `None` for a name it holds no record of.
    fn answer(&self, name: &str) -> Option<Vec<String>> {
        let mut looked = canonical(name);
        for _ in 0..MAX_ALIAS_HOPS {
            if let Some(addresses) = self.addresses.get(&looked) {
                return Some(addresses.clone());
            }
            looked = canonical(self.aliases.get(&looked)?);
        }
        None
    }
}

/// `name` as this DNS keys one: without the trailing dot that writes a name as absolute, and
/// lowercased, because DNS names are compared without regard to case.
fn canonical(name: &str) -> String {
    name.trim_end_matches('.').to_ascii_lowercase()
}

/// The resolver configuration one pod's containers are given: what the kubelet writes into
/// [`RESOLV_CONF_PATH`].
#[derive(Debug, Clone)]
pub struct PodResolverConfig {
    /// The servers a query is sent to, in the order they are tried.
    nameservers: Vec<String>,
    /// The domains a name with fewer than `ndots` dots is completed with, in order.
    searches: Vec<String>,
    /// The `ndots` option: the number of dots at which a name is tried as written first.
    ndots: usize,
}

impl PodResolverConfig {
    /// The configuration the kubelet writes for a pod of `namespace` whose spec is `spec`,
    /// on a cluster whose DNS service holds `nameserver` — and `None` for a pod this
    /// emulator states no resolver configuration for: one whose `dnsPolicy` inherits the
    /// NODE's own configuration, which nothing here models, and one resolving through a
    /// cluster DNS service the cluster does not hold.
    #[must_use]
    pub fn of(
        spec: &::serde_json::Value,
        namespace: &str,
        nameserver: Option<&str>,
    ) -> Option<Self> {
        let policy = spec
            .get("dnsPolicy")
            .and_then(::serde_json::Value::as_str)
            .filter(|policy| !policy.is_empty())
            // "Default to ClusterFirst": a pod that names no policy resolves through the
            // cluster's DNS.
            .unwrap_or(DNS_POLICY_CLUSTER_FIRST);
        let mut held = match policy {
            DNS_POLICY_CLUSTER_FIRST | DNS_POLICY_CLUSTER_FIRST_WITH_HOST_NET => Self {
                nameservers: vec![nameserver?.to_string()],
                searches: vec![
                    format!("{namespace}.{SERVICE_SUBDOMAIN}.{CLUSTER_DOMAIN}"),
                    format!("{SERVICE_SUBDOMAIN}.{CLUSTER_DOMAIN}"),
                    CLUSTER_DOMAIN.to_string(),
                ],
                ndots: CLUSTER_DNS_NDOTS,
            },
            // "None: it allows a Pod to ignore DNS settings from the Kubernetes
            // environment", so the whole configuration is the pod's own.
            DNS_POLICY_NONE => Self {
                nameservers: Vec::new(),
                searches: Vec::new(),
                ndots: 1,
            },
            // Every other policy takes the configuration of the NODE the pod runs on, which
            // this emulator models none of: nothing is written rather than a server nothing
            // answers at.
            _ => return None,
        };
        held.merge_pod_dns_config(spec.get("dnsConfig"));
        // A configuration naming no server resolves nothing, so there is none to write.
        (!held.nameservers.is_empty()).then_some(held)
    }

    /// Merge the pod's own `dnsConfig` into this configuration: "a list of DNS name server IP
    /// addresses ... will be appended to the base nameservers", "a list of DNS search domains
    /// ... will be appended to the base search path", and the options, of which `ndots` is the
    /// one this resolver reads.
    fn merge_pod_dns_config(&mut self, config: Option<&::serde_json::Value>) {
        let Some(config) = config else {
            return;
        };
        let texts = |member: &str| -> Vec<String> {
            config
                .get(member)
                .and_then(::serde_json::Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .filter_map(::serde_json::Value::as_str)
                .filter(|text| !text.is_empty())
                .map(str::to_string)
                .collect()
        };
        self.nameservers.extend(texts("nameservers"));
        self.searches.extend(texts("searches"));
        for option in config
            .get("options")
            .and_then(::serde_json::Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            let named = option.get("name").and_then(::serde_json::Value::as_str);
            if named != Some("ndots") {
                continue;
            }
            // The value is "value: string" on the pod's own option, so the number is read
            // out of the text the manifest carried.
            if let Some(ndots) = option
                .get("value")
                .and_then(::serde_json::Value::as_str)
                .and_then(|value| value.parse::<usize>().ok())
            {
                self.ndots = ndots.clamp(1, MAX_NDOTS);
            }
        }
        // What one manifest leaves the configuration holding, which is what every lookup of
        // its containers walks ([`MAX_NAMESERVERS`]).
        self.nameservers.truncate(MAX_NAMESERVERS);
        self.searches.truncate(MAX_SEARCH_DOMAINS);
    }

    /// This configuration as the FILE a container reads it out of, in the order the kubelet
    /// writes its lines.
    #[must_use]
    pub fn resolv_conf(&self) -> String {
        let mut lines: Vec<String> = self
            .nameservers
            .iter()
            .map(|server| format!("nameserver {server}"))
            .collect();
        if !self.searches.is_empty() {
            lines.push(format!("search {}", self.searches.join(" ")));
        }
        lines.push(format!("options ndots:{}", self.ndots));
        format!("{}\n", lines.join("\n"))
    }

    /// The names a lookup of `asked` tries, in the order a resolver tries them: a name
    /// written as absolute is tried as it stands, a name with at least `ndots` dots is tried
    /// as written before it is completed with the search domains, and every other name is
    /// completed with them first.
    fn candidates(&self, asked: &str) -> Vec<String> {
        let bare = asked.trim_end_matches('.').to_string();
        if asked.ends_with('.') {
            return vec![bare];
        }
        let completed: Vec<String> = self
            .searches
            .iter()
            .map(|domain| format!("{bare}.{domain}"))
            .collect();
        if bare.matches('.').count() >= self.ndots {
            ::std::iter::once(bare).chain(completed).collect()
        } else {
            completed.into_iter().chain(::std::iter::once(bare)).collect()
        }
    }
}

/// The DNS one pod's containers resolve through: the configuration written into them, and the
/// records the cluster's DNS answers out of.
#[derive(Debug, Clone, Default)]
pub struct PodDns {
    config: Option<PodResolverConfig>,
    records: ClusterDnsRecords,
}

impl PodDns {
    /// What the pod `spec` of `namespace` resolves through on the cluster `objects`.
    #[must_use]
    pub fn of(objects: &ClusterObjects, namespace: &str, spec: &::serde_json::Value) -> Self {
        let nameserver = cluster_dns_address(objects);
        Self {
            config: PodResolverConfig::of(spec, namespace, nameserver.as_deref()),
            records: ClusterDnsRecords::of(objects),
        }
    }

    /// The file the kubelet writes into every container of the pod, and `None` for a pod this
    /// emulator states no resolver configuration for.
    #[must_use]
    pub fn resolv_conf(&self) -> Option<String> {
        self.config
            .as_ref()
            .map(PodResolverConfig::resolv_conf)
    }

    /// The programs a container of this pod RESOLVES with, and `None` for a pod with no
    /// resolver configuration at all — a container of such a pod has no resolver installed,
    /// rather than one that answers out of nothing.
    #[must_use]
    pub fn programs(&self) -> Option<Box<dyn EnvironmentPrograms>> {
        let config = self.config.clone()?;
        Some(Box::new(ClusterResolver {
            config,
            records: self.records.clone(),
        }))
    }

    /// Whether a container of this pod runs the program `name`: the lookup client, installed
    /// in a container only where the pod has a resolver configuration to use it with.
    #[must_use]
    pub fn performs(&self, name: &str) -> bool {
        self.config.is_some() && command_base_name(name) == LOOKUP_CLIENT
    }
}

/// The address the DNS Service of the cluster `objects` holds, and `None` for a cluster that
/// holds no such Service — which is what a cluster not running the add-on that serves cluster
/// DNS is ([`CLUSTER_DNS_ADDON`]).
#[must_use]
pub fn cluster_dns_address(objects: &ClusterObjects) -> Option<String> {
    objects
        .namespaces
        .values()
        .filter_map(|scope| scope.services.get(DNS_SERVICE))
        .filter_map(|service| match service.address {
            ClusterAddress::Allocated(address) => Some(address),
            _ => None,
        })
        .map(|address| address.to_string())
        .next()
}

/// The resolver a container of one pod runs: the lookup client, answering out of that pod's
/// own configuration and the cluster's records.
#[derive(Debug, Clone)]
struct ClusterResolver {
    config: PodResolverConfig,
    records: ClusterDnsRecords,
}

impl EnvironmentPrograms for ClusterResolver {
    fn run(
        &self,
        name: &str,
        arguments: &[String],
        _files: &mut dyn ProgramFiles,
    ) -> Option<ProgramOutcome> {
        match command_base_name(name) {
            LOOKUP_CLIENT => self.looked_up(arguments),
            // Every other program is one this catalog does not provide.
            _ => None,
        }
    }
}

impl ClusterResolver {
    /// One invocation of the lookup client: `nslookup [-option=VALUE…] NAME [SERVER]`.
    ///
    /// `None` for an invocation written in a form this client does not read — an option it
    /// does not read, a type this DNS holds no records of, no name at all, or more operands
    /// than a name and a server — which the session then reports as a command it could not
    /// run, rather than answering a DIFFERENT query from the one it was given.
    fn looked_up(&self, arguments: &[String]) -> Option<ProgramOutcome> {
        let lookup = Lookup::read(arguments)?;
        // The server the query goes to: the one the invocation named, or the first the pod's
        // own configuration holds.
        let server = lookup
            .server
            .clone()
            .or_else(|| self.config.nameservers.first().cloned())?;
        // A server this cluster serves no DNS at answers nothing at all, which is what the
        // client reports: no query leaves this process to find out.
        if !self.config.nameservers.contains(&server) {
            return Some(ProgramOutcome {
                status: LOOKUP_FAILED,
                output: vec![NO_SERVERS_LINE.to_string()],
            });
        }
        let mut output = vec![
            format!("Server:\t\t{server}"),
            // The server's own address is written with the PORT the query was sent to, the
            // way the lookup client a container runs writes it — which is how a client
            // reading this output tells the server's address from the addresses answered.
            format!("Address:\t{server}:{DNS_PORT}"),
            String::new(),
        ];
        let answered = self
            .config
            .candidates(&lookup.name)
            .into_iter()
            .find_map(|candidate| {
                self.records
                    .answer(&candidate)
                    .map(|addresses| (candidate, addresses))
            });
        let status = match answered {
            Some((name, addresses)) => {
                for address in addresses {
                    output.push(format!("Name:\t{name}"));
                    output.push(format!("Address:\t{address}"));
                }
                LOOKUP_ANSWERED
            }
            None => {
                output.push(format!(
                    "** server can't find {}: {}",
                    lookup.name.trim_end_matches('.'),
                    self.unanswered_code(&lookup.name)
                ));
                LOOKUP_FAILED
            }
        };
        output.truncate(MAX_OUTPUT_LINES_PER_LOOKUP);
        Some(ProgramOutcome { status, output })
    }

    /// The code a lookup of `name` that got no address reports: inside the cluster's own
    /// domain the DNS is authoritative, so the name does not exist; outside it the query
    /// would be forwarded to a resolver upstream of the cluster, and this emulator holds
    /// none, so nothing answered it.
    fn unanswered_code(&self, name: &str) -> &'static str {
        if canonical(name).ends_with(&format!(".{CLUSTER_DOMAIN}")) {
            RESPONSE_NAME_ERROR
        } else {
            RESPONSE_SERVER_FAILURE
        }
    }
}

/// One invocation of the lookup client, as its arguments state it.
#[derive(Debug)]
struct Lookup {
    /// The name asked for.
    name: String,
    /// The server named after it, or `None` to ask the one the pod's configuration holds.
    server: Option<String>,
}

impl Lookup {
    /// `arguments` as one lookup, or `None` for a form this client does not perform.
    fn read(arguments: &[String]) -> Option<Self> {
        let mut name: Option<String> = None;
        let mut server: Option<String> = None;
        for argument in arguments {
            if !argument.starts_with('-') {
                if name.is_none() {
                    name = Some(argument.clone());
                } else if server.is_none() {
                    server = Some(argument.clone());
                } else {
                    return None;
                }
                continue;
            }
            // Every setting this client reads carries a value, so a bare one is a form it
            // does not read.
            let (option, value) = argument.split_once('=')?;
            if !LOOKUP_TYPE_OPTIONS.contains(&option) {
                return None;
            }
            // A type this DNS holds no records of is a form this client does not perform,
            // rather than a query answered as though it had named another.
            if !ADDRESS_RECORD_TYPES
                .iter()
                .any(|held| value.eq_ignore_ascii_case(held))
            {
                return None;
            }
        }
        Some(Self {
            name: name.filter(|name| !name.is_empty())?,
            server,
        })
    }
}
