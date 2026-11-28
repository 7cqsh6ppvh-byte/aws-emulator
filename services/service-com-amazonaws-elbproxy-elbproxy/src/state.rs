// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-elbproxy-elbproxy service.
//!
//! The service's primary resource is the PROXY, and this module is the one place a proxy
//! lives: `CreateProxy` writes a [`Proxy`] record here, and `GetProxy`,
//! `GetProxyConfigurationContents`, `ListProxies` and `DeleteProxy` all render their
//! answers from that record rather than from the request that reached them. So a value a
//! create reported is the value every later read reports, and a value no read reports was
//! never stored.
//!
//! Three things are DERIVED on every read rather than frozen at create time, because the
//! clock moves them:
//!
//! * a proxy's [`ProxyStatus`] — a create hands back a proxy that is still being built, and
//!   the clock owes it `active` [`PROXY_READY_AFTER`] later whether or not anybody calls
//!   again ([`Proxy::status`]);
//! * a deleted proxy's status, for the same reason in the other direction
//!   ([`DeletedProxy::status`]);
//! * the Availability Zones a proxy's subnets lie in, which are Amazon EC2's facts rather
//!   than this service's (`network_placement`).

mod network_placement;
mod published_dns_name;

pub use network_placement::*;
pub use published_dns_name::*;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use crate::ops::types::{
    CertificateAssociation, ConfigurationMetadata, CreateProxyOutput, DeleteProxyOutput,
    GetProxyConfigurationContentsOutput, GetProxyOutput, ProxyNetworkConfiguration, ProxyStatus,
    ProxySummary,
};

/// The ARN namespace of this service, from `smithy_query(query="service_info")`:
/// `awsService.arnNamespace` = `elasticloadbalancing`, which is also the SigV4 signing name
/// it shares with the two Elastic Load Balancing APIs.
pub const ARN_NAMESPACE: &str = "elasticloadbalancing";

/// The region an ARN is minted in when the request carries no SigV4 credential scope to
/// read one from (an unsigned call in a test, say).
pub const DEFAULT_REGION: &str = "us-east-1";

/// The status code of a proxy that is still being built: `ProxyStatusCode`'s
/// `create-in-progress`, "the proxy is being created"
/// (`smithy_query(query="shape",shape="ProxyStatusCode")`).
pub const STATUS_CREATE_IN_PROGRESS: &str = "create-in-progress";

/// The status code of a proxy that has finished being built: `active`, "the proxy is
/// active".
pub const STATUS_ACTIVE: &str = "active";

/// The status code of a proxy whose delete has been accepted: `delete-in-progress`, "the
/// proxy is being deleted".
pub const STATUS_DELETE_IN_PROGRESS: &str = "delete-in-progress";

/// The status code of a proxy whose delete has finished: `deleted`, "the proxy has been
/// deleted".
pub const STATUS_DELETED: &str = "deleted";

/// How long after the call that starts it a clock-owed proxy transition falls due:
/// `create-in-progress` -> `active` for a create, and `delete-in-progress` -> `deleted`
/// for a delete.
///
/// A span this emulator chooses, not one AWS documents — it is never zero, so a caller
/// that reads a proxy straight after creating it still sees the transient status a real
/// client has to poll through, and it is short enough that a client script does not wait
/// on the emulator. The instant each move falls due is STORED
/// ([`Proxy::ready_at`]), so nothing sleeps for it: a read compares the clock to that
/// instant.
pub const PROXY_READY_AFTER: Duration = Duration::from_secs(3);

/// The most proxies this emulator holds for the account.
///
/// The store grows one record per create, and a record carries the configuration bytes the
/// request submitted, so without a ceiling a caller could grow it until the host ran out of
/// memory. Past it a create is refused with the modelled `ServiceQuotaExceededException`
/// rather than stored; AWS publishes no proxies-per-account quota for this service, so this
/// is the emulator's own bound on its store.
pub const MAX_PROXIES_PER_ACCOUNT: usize = 50;

/// The most `clientToken` -> proxy entries the store keeps, so the idempotency index cannot
/// grow without limit from calls that are refused or whose proxy was deleted
/// ([`ComAmazonawsElbproxyElbproxyState::remember_client_token`]).
pub const MAX_CLIENT_TOKENS: usize = 4 * MAX_PROXIES_PER_ACCOUNT;

/// The most deleted-proxy records the store keeps, so a repeat of an `@idempotent`
/// `DeleteProxy` can be answered from state rather than from the identifier the request
/// echoed ([`ComAmazonawsElbproxyElbproxyState::delete_proxy`]).
pub const MAX_DELETED_PROXIES: usize = MAX_PROXIES_PER_ACCOUNT;

/// The page size `ListProxies` uses when the caller sends no `maxResults`, and the ceiling
/// on any page: the maximum the model allows for `maxResults` (range 1..100). So an omitted
/// `maxResults` cannot render the whole store into one response, and the walk under the
/// state lock is bounded by a constant.
pub const MAX_PAGE_SIZE: usize = 100;

/// The most subnets one create may place a proxy in.
///
/// A proxy runs in the Availability Zones its subnets lie in, one node per zone, and the
/// most zones any AWS Region publishes is six (`service_common::aws_availability_zones`), so
/// a placement well past that names more subnets than a proxy can use. `SubnetDetailsList`
/// bounds its length at `min: 1` and nothing else
/// (`smithy_query(query="shape",shape="SubnetDetailsList")`), and this list is both what a
/// create RESOLVES against the account's network and what the stored record carries, so
/// without a ceiling one request could choose how much work a create does and how much it
/// stores.
pub const MAX_SUBNETS_PER_PROXY: usize = 16;

/// The most security groups one create may attach a proxy to, bounded for the same reason
/// [`MAX_SUBNETS_PER_PROXY`] is: `SecurityGroupDetailsList` carries no maximum either, and
/// every id in it is stored on the proxy.
pub const MAX_SECURITY_GROUPS_PER_PROXY: usize = 16;

/// The most attributes one create may set on a proxy. `ProxyAttributeList` carries no
/// maximum, and each entry is a key of up to 1024 and a value of up to 2048 characters that
/// the record holds for as long as the proxy lives.
pub const MAX_ATTRIBUTES_PER_PROXY: usize = 64;

/// The message a request whose list is longer than this service admits is refused with: the
/// member it was carried in and the ceiling it has to fit, in the form AWS words a
/// constraint violation of a member.
pub fn list_too_long_message(member: &str, limit: usize) -> String {
    format!(
        "1 validation error detected: Value at '{member}' failed to satisfy constraint: \
         Member must have length less than or equal to {limit}"
    )
}

/// Per-service state for com-amazonaws-elbproxy-elbproxy. A handler reaches it through [`service_state`].
///
/// `BTreeMap` rather than `HashMap` so `ListProxies` iterates in ARN order: the model
/// paginates it with an opaque `nextToken`, which can only resume a page from a stable
/// ordering.
#[derive(Debug, Default)]
pub struct ComAmazonawsElbproxyElbproxyState {
    /// Every proxy the account holds, by ARN — the identifier every other operation names
    /// one by (`ProxyIdentifier`).
    pub proxies: BTreeMap<String, Proxy>,
    /// The ARN of the proxy each NAME is taken by: "the name must be unique within your
    /// account for the Region" (`CreateProxyRequest$name`), so a create whose name is
    /// already here is a conflict.
    pub proxies_by_name: BTreeMap<String, String>,
    /// The ARN the proxy created with each `clientToken` carries, so a replay of that same
    /// create is answered with the proxy the first call made instead of creating a second
    /// one. Bounded by [`MAX_CLIENT_TOKENS`].
    pub client_tokens: BTreeMap<String, String>,
    /// The proxies that have been DELETED, by ARN: what a repeat of the `@idempotent`
    /// `DeleteProxy` is answered from. Bounded by [`MAX_DELETED_PROXIES`].
    pub deleted: BTreeMap<String, DeletedProxy>,
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsElbproxyElbproxyState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsElbproxyElbproxyState>)
}

/// The region the caller signed for, so an ARN this emulator mints carries the same region
/// the client addressed. Falls back to [`DEFAULT_REGION`] when the request carries no SigV4
/// credential scope.
pub fn request_region(parts: &::http::request::Parts) -> String {
    ::emulator_server::sigv4_credential_scope(&parts.headers)
        .map(|scope| scope.region)
        .unwrap_or_else(|| DEFAULT_REGION.to_string())
}

/// A process-unique sequence number, so two proxies created inside the same nanosecond
/// still get distinct ids.
static ID_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// The number of hex characters a proxy's generated id carries.
///
/// The identifier every other operation names a proxy by is
/// `arn:…:proxy/<name>:<id>` with `<id>` matching `[a-zA-Z0-9]+`
/// (`ProxyIdentifier`'s pattern), and the id in the model's own examples is 16 hex
/// characters, so that is the width minted here.
const PROXY_ID_HEX_LENGTH: usize = 16;

/// A fresh proxy id: 16 hex characters, unique BY CONSTRUCTION rather than by chance.
///
/// SHA-256 (the `sha2` crate) over the proxy's name, the region it is created in, the
/// creation instant and a process-unique counter, truncated to [`PROXY_ID_HEX_LENGTH`] hex
/// characters.
fn mint_proxy_id(name: &str, region: &str, created_at: SystemTime) -> String {
    use ::sha2::{Digest, Sha256};

    let nanos = created_at
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = ID_SEQUENCE.fetch_add(1, Ordering::Relaxed);

    let mut hasher = Sha256::new();
    hasher.update(name.as_bytes());
    hasher.update(region.as_bytes());
    hasher.update(nanos.to_be_bytes());
    hasher.update(sequence.to_be_bytes());
    ::hex::encode(hasher.finalize())
        .chars()
        .take(PROXY_ID_HEX_LENGTH)
        .collect()
}

/// `arn:aws:elasticloadbalancing:<region>:<account>:proxy/<name>:<id>` — the form
/// `ProxyIdentifier`'s own pattern requires of the value every other operation names a
/// proxy by.
pub fn proxy_arn(region: &str, name: &str, id: &str) -> String {
    ::engine::emulator_arn(ARN_NAMESPACE, region, &format!("proxy/{name}:{id}"))
}

/// The SHA-256 hash of `bytes`, as the hexadecimal string `ConfigurationMetadata`'s
/// `configFileHash` ("the SHA-256 hash of the configuration file") and `configArchiveHash`
/// carry.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use ::sha2::{Digest, Sha256};

    ::hex::encode(Sha256::digest(bytes))
}

/// `SystemTime` as the modelled `Timestamp`, keeping sub-second precision so a read reports
/// the instant that was stored.
pub fn as_timestamp(instant: SystemTime) -> ::aws_smithy_types::DateTime {
    ::aws_smithy_types::DateTime::from(instant)
}

/// The pagination cursor for a page that starts at `key`.
///
/// Hex of the key rather than the key itself, so a caller can read no structure into the
/// token and has nothing to build one from: a `nextToken` is opaque and only ever travels
/// back unchanged.
pub fn encode_cursor(key: &str) -> String {
    ::hex::encode(key.as_bytes())
}

/// The inclusive start key a cursor minted by [`encode_cursor`] carries, or `None` when the
/// token was not minted by this service — which a list operation refuses rather than
/// silently treating as a start key.
pub fn decode_cursor(token: &str) -> Option<String> {
    String::from_utf8(::hex::decode(token).ok()?).ok()
}

/// One page of a `@paginated` list operation of this service.
pub struct Page<T> {
    /// The page's items, in key order.
    pub items: Vec<T>,
    /// The opaque cursor the next page resumes from, or `None` when this page is the last.
    pub next_token: Option<String>,
}

/// Read one page out of a key-ordered collection.
///
/// The model paginates `ListProxies` with `@paginated(inputToken: nextToken, outputToken:
/// nextToken, pageSize: maxResults, items: items)`, so: items come back in key order, at
/// most `max_results` of them, and the page resumes at `start` — the key a caller's
/// `nextToken` decoded to, via [`decode_cursor`]. `maxResults` is modelled `1..100` and is
/// refused outside that range before a handler runs; an absent or larger one is clamped to
/// [`MAX_PAGE_SIZE`], so no response renders more than one page however large the store is.
/// The returned token is already encoded, and the last page carries none.
///
/// Shared by every list operation of this service, so the three lists still scaffolded
/// (`ListCertificateAssociations`, `ListProxyUpdates`, `ListProxyVersions`) page the same
/// way when they are written.
pub fn page<V, T>(
    source: &BTreeMap<String, V>,
    start: Option<&str>,
    max_results: Option<i32>,
    render: impl Fn(&V) -> T,
) -> Page<T> {
    let cap = max_results
        .filter(|requested| *requested > 0)
        .and_then(|requested| usize::try_from(requested).ok())
        .unwrap_or(MAX_PAGE_SIZE)
        .min(MAX_PAGE_SIZE);
    let start = start.unwrap_or_default().to_string();

    let mut items = Vec::new();
    let mut resume_from = None;
    for (key, value) in source.range(start..) {
        if items.len() >= cap {
            resume_from = Some(encode_cursor(key));
            break;
        }
        items.push(render(value));
    }

    Page {
        items,
        next_token: resume_from,
    }
}

/// The identity a create mints for a proxy: the id that distinguishes it from every other
/// proxy of that name the account ever had, the ARN that carries that id, and the DNS name
/// the proxy publishes.
#[derive(Debug, Clone)]
pub struct ProxyIdentity {
    pub id: String,
    pub arn: String,
    pub dns_name: String,
}

/// Mint the identity of the proxy `name` being created in `region` at `created_at`, to be
/// published in `zone` ([`announced_zone`]).
pub fn mint_identity(
    region: &str,
    zone: &str,
    name: &str,
    created_at: SystemTime,
) -> ProxyIdentity {
    let id = mint_proxy_id(name, region, created_at);
    ProxyIdentity {
        arn: proxy_arn(region, name, &id),
        dns_name: published_dns_name(region, name, &id, zone),
        id,
    }
}

/// The `configurationMetadata` of a proxy whose stored configuration is `config_file` and
/// `config_archive`, as of `updated_at`.
///
/// `configFileHash` is "the SHA-256 hash of the configuration file" and `configArchiveHash`
/// "the SHA-256 hash of the configuration archive. This value is absent when the proxy does
/// not have a configuration archive" — so each hash is taken over the bytes that were
/// STORED, and each is absent exactly when those bytes are, with the instant they were
/// stored beside it.
pub fn configuration_metadata(
    config_file: Option<&[u8]>,
    config_archive: Option<&[u8]>,
    updated_at: SystemTime,
) -> ConfigurationMetadata {
    ConfigurationMetadata {
        config_file_hash: config_file.map(sha256_hex),
        config_archive_hash: config_archive.map(sha256_hex),
        config_file_last_updated_at: config_file.map(|_| as_timestamp(updated_at)),
        config_archive_last_updated_at: config_archive.map(|_| as_timestamp(updated_at)),
    }
}

/// The message a read of a proxy this account does not hold is refused with.
///
/// Built from the request: the identifier it named is the only thing the caller can act on,
/// and the refusal names the KIND of identifier it was given — `ProxyIdentifier` is an ARN
/// by its own pattern. Worded the way the Elastic Load Balancing endpoint this service
/// shares its signing name with words a refusal about a resource addressed by its ARN, so
/// one endpoint does not word that one fact two ways.
///
/// The ONE wording, shared by every operation that resolves a `proxyIdentifier`.
pub fn proxy_not_found_message(identifier: &str) -> String {
    format!("Proxy ARN '{identifier}' not found")
}

/// The message a call whose `proxyIdentifier` resolves to no proxy of this account is
/// refused with, worded as this service's own `ValidationException`.
///
/// Built from the request: the identifier it named is the only thing the caller can act on.
/// `DeleteProxy` is the operation that states it — the model declares no not-found error for
/// it, and its output requires the identity of a proxy it deleted, which an identifier this
/// account never held a proxy for names none of.
pub fn proxy_identifier_refusal_message(identifier: &str) -> String {
    format!(
        "1 validation error detected: Value '{identifier}' at 'proxyIdentifier' failed to \
         satisfy constraint: Member must be the ARN of a proxy in this account"
    )
}

/// A proxy, as stored.
///
/// Every member each of the five implemented operations reports comes from this record:
/// the identity minted for it, the configuration bytes the create submitted, the network
/// configuration resolved for it, and the instants its clock-owed status is read against.
#[derive(Debug, Clone)]
pub struct Proxy {
    pub arn: String,
    pub name: String,
    /// `ProxyType`, whose only value is `envoy`.
    pub proxy_type: String,
    pub proxy_version: String,
    pub dns_name: String,
    pub role_arn: String,
    pub network_configuration: ProxyNetworkConfiguration,
    pub created_at: SystemTime,
    /// When this proxy's `create-in-progress` -> `active` move falls due
    /// ([`PROXY_READY_AFTER`]).
    pub ready_at: SystemTime,
    pub customer_kms_key_arn: Option<String>,
    /// The configuration file bytes the create submitted, held as submitted: what
    /// `GetProxyConfigurationContents` returns and what `configFileHash` is taken over.
    pub config_file: Option<Vec<u8>>,
    /// The configuration archive bytes the create submitted, on the same terms.
    pub config_archive: Option<Vec<u8>>,
    pub configuration_metadata: ConfigurationMetadata,
    /// The proxy's attributes, by key, for `GetProxyAttributes` and
    /// `UpdateProxyAttributes` to read and write when they are written.
    pub attributes: BTreeMap<String, String>,
    /// The proxy's tags, by key, for the tagging operations to read and write when they are
    /// written. Removed with the proxy by [`ComAmazonawsElbproxyElbproxyState::delete_proxy`].
    pub tags: BTreeMap<String, String>,
    /// The certificates associated with this proxy, by certificate ARN, for
    /// `AssociateCertificate` and its siblings. Removed with the proxy too.
    pub certificate_associations: BTreeMap<String, CertificateAssociation>,
    /// The `@idempotencyToken` the create carried, so a replay of that same call can be
    /// recognised ([`Proxy::is_replay_of`]).
    pub client_token: Option<String>,
}

impl Proxy {
    /// A digest of everything a create submitted about this proxy.
    ///
    /// The stored members are plain `#[derive(Debug)]` data, so their rendering is total
    /// and deterministic — enough to tell "the same create, replayed" from "a different
    /// create carrying a token that was already used" without a `PartialEq` bound on the
    /// whole shape closure. The configuration bytes are represented by their SHA-256
    /// hashes, which the record already holds, so a megabyte of configuration is not
    /// formatted to compare two calls.
    ///
    /// The network configuration is in it as the placement the create RESOLVED
    /// (`network_placement`), which is what the record carries: it names the subnets, the
    /// security groups and the IP addressability the request asked for, so a token reused
    /// with a different placement is a different create. Where nothing at all is known
    /// about either placement — an emulator with no EC2 to ask, which reports no subnet and
    /// no VPC — the two creates are indistinguishable in state, and the replay is answered
    /// as one.
    fn submitted_digest(&self) -> String {
        format!(
            "{}|{}|{}|{}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
            self.name,
            self.proxy_type,
            self.proxy_version,
            self.role_arn,
            self.customer_kms_key_arn,
            self.configuration_metadata.config_file_hash,
            self.configuration_metadata.config_archive_hash,
            self.attributes,
            self.tags,
            self.network_configuration,
        )
    }

    /// Whether `candidate` is a replay of the create that made this record: the same
    /// `clientToken` AND the same submitted proxy.
    ///
    /// `clientToken` is "a unique, case-sensitive identifier that you provide to ensure the
    /// idempotency of the request" (`CreateProxyRequest$clientToken`), so the same token
    /// with the same input is answered with the proxy that token already made; the same
    /// token carrying a DIFFERENT proxy is a conflict rather than a replay.
    pub fn is_replay_of(&self, candidate: &Proxy) -> bool {
        self.client_token.is_some()
            && self.client_token == candidate.client_token
            && self.submitted_digest() == candidate.submitted_digest()
    }

    /// This proxy's status as of `now`.
    ///
    /// DERIVED, not stored: a create hands back a proxy in the non-terminal
    /// `create-in-progress` state, and the clock owes it `active` once
    /// [`PROXY_READY_AFTER`] has passed — whether or not anybody called again. `reasons` is
    /// `@required` and is empty for both: no reason applies to a proxy that is simply being
    /// built or simply serving.
    pub fn status(&self, now: SystemTime) -> ProxyStatus {
        let code = match now < self.ready_at {
            true => STATUS_CREATE_IN_PROGRESS,
            false => STATUS_ACTIVE,
        };
        ProxyStatus {
            code: code.to_string(),
            reasons: Vec::new(),
        }
    }

    /// The VPC this proxy is placed in, which is the `vpcId` of its own network
    /// configuration — the member `ListProxies` reports per proxy.
    pub fn vpc_id(&self) -> Option<String> {
        self.network_configuration.vpc_configuration.vpc_id.clone()
    }

    /// The stored proxy as `CreateProxy`'s own output.
    pub fn to_create_output(&self, now: SystemTime) -> CreateProxyOutput {
        CreateProxyOutput {
            arn: Some(self.arn.clone()),
            name: Some(self.name.clone()),
            r#type: Some(self.proxy_type.clone()),
            proxy_version: Some(self.proxy_version.clone()),
            dns_name: Some(self.dns_name.clone()),
            role_arn: Some(self.role_arn.clone()),
            network_configuration: Some(self.network_configuration.clone()),
            status: Some(self.status(now)),
            configuration_metadata: Some(self.configuration_metadata.clone()),
            created_at: Some(as_timestamp(self.created_at)),
            customer_kms_key_arn: self.customer_kms_key_arn.clone(),
        }
    }

    /// The stored proxy as `GetProxy`'s output — the same members `CreateProxy` reported,
    /// read back out of the record that create wrote.
    pub fn to_get_output(&self, now: SystemTime) -> GetProxyOutput {
        GetProxyOutput {
            arn: Some(self.arn.clone()),
            name: Some(self.name.clone()),
            r#type: Some(self.proxy_type.clone()),
            proxy_version: Some(self.proxy_version.clone()),
            dns_name: Some(self.dns_name.clone()),
            role_arn: Some(self.role_arn.clone()),
            network_configuration: Some(self.network_configuration.clone()),
            status: Some(self.status(now)),
            configuration_metadata: Some(self.configuration_metadata.clone()),
            created_at: Some(as_timestamp(self.created_at)),
            customer_kms_key_arn: self.customer_kms_key_arn.clone(),
        }
    }

    /// The stored proxy as the `ProxySummary` `ListProxies` reports.
    pub fn to_summary(&self, now: SystemTime) -> ProxySummary {
        ProxySummary {
            arn: Some(self.arn.clone()),
            name: Some(self.name.clone()),
            r#type: Some(self.proxy_type.clone()),
            dns_name: Some(self.dns_name.clone()),
            vpc_id: self.vpc_id(),
            status: Some(self.status(now)),
            created_at: Some(as_timestamp(self.created_at)),
        }
    }

    /// The configuration contents of this proxy, as `GetProxyConfigurationContents` reports
    /// them: the bytes the create stored, each included only when the request asked for it.
    ///
    /// "Retrieves the configuration file, the configuration archive, or both for the
    /// specified proxy" — `includeConfigFile` and `includeConfigArchive` select which, so a
    /// member the request did not ask for is absent rather than empty, and one it asked for
    /// that the proxy does not have is absent too.
    pub fn to_configuration_contents(
        &self,
        include_config_file: bool,
        include_config_archive: bool,
    ) -> GetProxyConfigurationContentsOutput {
        GetProxyConfigurationContentsOutput {
            configuration_file_contents: include_config_file
                .then(|| self.config_file.clone())
                .flatten(),
            configuration_archive_contents: include_config_archive
                .then(|| self.config_archive.clone())
                .flatten(),
            configuration_metadata: Some(self.configuration_metadata.clone()),
            customer_kms_key_arn: self.customer_kms_key_arn.clone(),
        }
    }
}

/// A proxy that has been deleted: what the account still knows about it once its record is
/// gone.
///
/// `DeleteProxy` is `@idempotent` and its output carries the `arn` and `name` of the proxy
/// it deleted as `@required` members, so a repeat of the same call has to answer with that
/// same identity — and this is where it comes from. The model declares no
/// `ResourceNotFoundException` for the operation, so the repeat is a success rather than a
/// refusal.
#[derive(Debug, Clone)]
pub struct DeletedProxy {
    pub arn: String,
    pub name: String,
    /// When this proxy's `delete-in-progress` -> `deleted` move falls due
    /// ([`PROXY_READY_AFTER`]).
    pub deleted_due_at: SystemTime,
}

impl DeletedProxy {
    /// This deleted proxy's status as of `now`: `delete-in-progress` until the clock has
    /// made the delete due, `deleted` after. Derived for the same reason
    /// [`Proxy::status`] is.
    pub fn status(&self, now: SystemTime) -> ProxyStatus {
        let code = match now < self.deleted_due_at {
            true => STATUS_DELETE_IN_PROGRESS,
            false => STATUS_DELETED,
        };
        ProxyStatus {
            code: code.to_string(),
            reasons: Vec::new(),
        }
    }

    /// This deleted proxy as `DeleteProxy`'s output.
    pub fn to_delete_output(&self, now: SystemTime) -> DeleteProxyOutput {
        DeleteProxyOutput {
            arn: self.arn.clone(),
            name: self.name.clone(),
            status: Some(self.status(now)),
        }
    }
}

impl ComAmazonawsElbproxyElbproxyState {
    /// The proxy `identifier` names, or `None` when the account holds none.
    pub fn proxy(&self, identifier: &str) -> Option<&Proxy> {
        self.proxies.get(identifier)
    }

    /// Store `proxy` and answer the record as stored, so a create reports what a later read
    /// will report and not the value it was about to store.
    ///
    /// The name index and the idempotency index are written with it, so the next create of
    /// that name conflicts and a replay of that token is recognised.
    pub fn insert_proxy(&mut self, proxy: Proxy) -> &Proxy {
        let arn = proxy.arn.clone();
        self.proxies_by_name.insert(proxy.name.clone(), arn.clone());
        if let Some(token) = proxy.client_token.clone() {
            self.remember_client_token(token, arn.clone());
        }
        self.proxies.entry(arn).or_insert(proxy)
    }

    /// Index `token` to `arn`, making room first when the index is full.
    ///
    /// Bounded by [`MAX_CLIENT_TOKENS`]: a caller sends a fresh `clientToken` per attempt,
    /// including attempts that are refused, so the index would otherwise grow with the
    /// number of calls rather than with the number of proxies. A token whose proxy the
    /// account no longer holds is dropped first — it can no longer answer a replay with
    /// anything — and only when none of those is left does the first entry in key order go.
    pub fn remember_client_token(&mut self, token: String, arn: String) {
        while self.client_tokens.len() >= MAX_CLIENT_TOKENS {
            let stale = self
                .client_tokens
                .iter()
                .find(|(_, held)| !self.proxies.contains_key(*held))
                .map(|(token, _)| token.clone())
                .or_else(|| self.client_tokens.keys().next().cloned());
            let Some(stale) = stale else {
                break;
            };
            self.client_tokens.remove(&stale);
        }
        self.client_tokens.insert(token, arn);
    }

    /// The proxy a `clientToken` already created, when that token created one this account
    /// still holds.
    pub fn proxy_of_client_token(&self, token: &str) -> Option<&Proxy> {
        let arn = self.client_tokens.get(token)?;
        self.proxies.get(arn)
    }

    /// Delete the proxy `identifier` names — it and the tags and certificate associations it
    /// holds — and answer what the account now knows about it.
    ///
    /// `None` only when the identifier names no proxy this account ever held. A proxy that
    /// was already deleted answers its stored [`DeletedProxy`], which is what makes a repeat
    /// of this `@idempotent` operation answer the same identity as the first call.
    pub fn delete_proxy(&mut self, identifier: &str, now: SystemTime) -> Option<&DeletedProxy> {
        if let Some(proxy) = self.proxies.remove(identifier) {
            // The name is free again, and the tags, attributes and certificate associations
            // the record carried went with it.
            if self.proxies_by_name.get(&proxy.name) == Some(&proxy.arn) {
                self.proxies_by_name.remove(&proxy.name);
            }
            // Bounded by [`MAX_DELETED_PROXIES`]: the record whose delete fell due
            // longest ago is the one a repeat is least likely to still be asking about.
            while self.deleted.len() >= MAX_DELETED_PROXIES {
                let oldest = self
                    .deleted
                    .values()
                    .min_by_key(|record| record.deleted_due_at)
                    .map(|record| record.arn.clone());
                let Some(oldest) = oldest else {
                    break;
                };
                self.deleted.remove(&oldest);
            }
            self.deleted.insert(
                proxy.arn.clone(),
                DeletedProxy {
                    arn: proxy.arn.clone(),
                    name: proxy.name.clone(),
                    deleted_due_at: now + PROXY_READY_AFTER,
                },
            );
        }
        self.deleted.get(identifier)
    }
}
