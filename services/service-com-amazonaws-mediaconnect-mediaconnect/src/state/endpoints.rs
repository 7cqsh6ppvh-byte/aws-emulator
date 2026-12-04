// SPDX-License-Identifier: CC0-1.0

//! The endpoint records this service stores — source endpoints and destination endpoints —
//! with the value sets, the derivations and the connection rule their operations share.
//!
//! An endpoint is one END of a content path: a SOURCE endpoint is where content comes from
//! and a DESTINATION endpoint is where it goes, and ConnectEndpoints joins one of each. Each
//! kind is either `STANDARD` — an external peer reached over a standard protocol — or a
//! projection of a ROUTER resource this store already holds (a router output behind a source
//! endpoint, a router input behind a destination endpoint). Everything an endpoint reports
//! about that router resource is read from the router record itself
//! ([`ComAmazonawsMediaconnectMediaconnectState::source_endpoint_projection`]), so the two
//! reads cannot disagree, and the reverse relation a router resource reports
//! (`RouterInput$AssociatedDestinationEndpointArns`,
//! `RouterOutput$AssociatedSourceEndpointArns`) is counted off the endpoint records rather
//! than held a second time on the router record.

use super::*;

/// The `EndpointLifecycle` enum the model declares
/// (`smithy_query(query="shape",shape="EndpointLifecycle")`: MANAGED | UNMANAGED) — "the
/// entity that manages the lifecycle of the source endpoint": `MANAGED` when MediaConnect
/// does, `UNMANAGED` when the caller does. Which one an endpoint reports follows from the
/// router configuration it projects ([`endpoint_lifecycle_of`]) rather than from a request
/// member, because no register request carries one.
pub const ENDPOINT_LIFECYCLE_MANAGED: &str = "MANAGED";
/// See [`ENDPOINT_LIFECYCLE_MANAGED`].
pub const ENDPOINT_LIFECYCLE_UNMANAGED: &str = "UNMANAGED";

/// The `SourceEndpointType` enum the model declares
/// (`smithy_query(query="shape",shape="SourceEndpointType")`: STANDARD | ROUTER_OUTPUT) —
/// the kind of a source endpoint, DERIVED from the variant of the
/// `SourceEndpointConfiguration` it was registered with rather than asked for, exactly as a
/// router input's type is derived from its configuration ([`router_input_type`]).
/// [`source_endpoint_type`] is the one mapping.
pub const SOURCE_ENDPOINT_TYPE_STANDARD: &str = "STANDARD";
/// See [`SOURCE_ENDPOINT_TYPE_STANDARD`].
pub const SOURCE_ENDPOINT_TYPE_ROUTER_OUTPUT: &str = "ROUTER_OUTPUT";

/// The `DestinationEndpointType` enum the model declares
/// (`smithy_query(query="shape",shape="DestinationEndpointType")`: STANDARD | ROUTER_INPUT)
/// — the destination-side counterpart of [`SOURCE_ENDPOINT_TYPE_STANDARD`], resolved by
/// [`destination_endpoint_type`].
pub const DESTINATION_ENDPOINT_TYPE_STANDARD: &str = "STANDARD";
/// See [`DESTINATION_ENDPOINT_TYPE_STANDARD`].
pub const DESTINATION_ENDPOINT_TYPE_ROUTER_INPUT: &str = "ROUTER_INPUT";

/// The registration states an endpoint of either kind reaches
/// (`smithy_query(query="shape",shape="SourceEndpointRegistrationState")` and
/// `…shape="DestinationEndpointRegistrationState"` declare the same four values:
/// REGISTERED | REGISTERING | DEREGISTERING | REGISTRATION_FAILED).
///
/// A register call answers an endpoint in the non-terminal `REGISTERING`, which the clock
/// settles into `REGISTERED` one [`TRANSITION_SPAN`] later, so a caller reading the endpoint
/// straight after the call still sees the registration in flight. `REGISTRATION_FAILED` is
/// not reached: nothing in this emulator fails a registration, so no call puts an endpoint
/// there.
pub const ENDPOINT_REGISTRATION_STATE_REGISTERING: &str = "REGISTERING";
/// See [`ENDPOINT_REGISTRATION_STATE_REGISTERING`].
pub const ENDPOINT_REGISTRATION_STATE_REGISTERED: &str = "REGISTERED";
/// See [`ENDPOINT_REGISTRATION_STATE_REGISTERING`]. The state a deregistered endpoint is
/// answered in while its deregistration is in progress; neither registration-state enum
/// carries a terminal deregistered value, so the record LEAVES the store once the clock
/// completes the deregistration — a hard delete, like a router input's
/// ([`StoredRouterInput::removal_due_at`]).
pub const ENDPOINT_REGISTRATION_STATE_DEREGISTERING: &str = "DEREGISTERING";

/// The connection states an endpoint of either kind reaches
/// (`smithy_query(query="shape",shape="SourceEndpointConnectionState")` and
/// `…shape="DestinationEndpointConnectionState"` declare the same four values: CONNECTED |
/// DISCONNECTED | CONNECTING | DISCONNECTING).
///
/// ConnectEndpoints and DisconnectEndpoints both answer `202 Accepted`, so the connection
/// they record is reported in the non-terminal `CONNECTING` / `DISCONNECTING` until the
/// clock settles it one [`TRANSITION_SPAN`] later
/// ([`StoredSourceEndpoint::begin_connection_change`]).
pub const ENDPOINT_CONNECTION_STATE_CONNECTED: &str = "CONNECTED";
/// See [`ENDPOINT_CONNECTION_STATE_CONNECTED`].
pub const ENDPOINT_CONNECTION_STATE_DISCONNECTED: &str = "DISCONNECTED";
/// See [`ENDPOINT_CONNECTION_STATE_CONNECTED`].
pub const ENDPOINT_CONNECTION_STATE_CONNECTING: &str = "CONNECTING";
/// See [`ENDPOINT_CONNECTION_STATE_CONNECTED`].
pub const ENDPOINT_CONNECTION_STATE_DISCONNECTING: &str = "DISCONNECTING";

/// `ResourceShareOwnership` (`smithy_query(query="shape",shape="ResourceShareOwnership")`:
/// OWNED | CONSUMED) — "indicates whether this account owns the source endpoint or consumes
/// it from another account through RAM". Every endpoint this store holds was registered by
/// this account, so it is the one this account OWNS; a CONSUMED endpoint would have to arrive
/// through Resource Access Manager, which no operation of this service performs.
pub const RESOURCE_SHARE_OWNERSHIP_OWNED: &str = "OWNED";

/// `ResourceShareState` (`smithy_query(query="shape",shape="ResourceShareState")`: SHARED |
/// UNSHARED) — the sharing state of an endpoint this account owns. "To change how an endpoint
/// is shared, use RAM" (`smithy_query(query="shape",shape="ResourceShareDetails")`), and this
/// service has no operation that shares one, so every owned endpoint is UNSHARED.
pub const RESOURCE_SHARE_STATE_UNSHARED: &str = "UNSHARED";

/// `EndpointEncryptionType` (`smithy_query(query="shape",shape="EndpointEncryptionType")`:
/// SECRETS_MANAGER | AUTOMATIC) — "SECRETS_MANAGER: the decryption key or passphrase is
/// stored in Secrets Manager; AUTOMATIC: MediaConnect determines the decryption key when the
/// endpoint connects". Which one an endpoint reports follows from the key configuration it
/// carries, so the pair is resolved in one place
/// ([`endpoint_encryption_of_configuration`]).
pub const ENDPOINT_ENCRYPTION_TYPE_SECRETS_MANAGER: &str = "SECRETS_MANAGER";
/// See [`ENDPOINT_ENCRYPTION_TYPE_SECRETS_MANAGER`].
pub const ENDPOINT_ENCRYPTION_TYPE_AUTOMATIC: &str = "AUTOMATIC";

/// `EndpointEncryptionSecretType`
/// (`smithy_query(query="shape",shape="EndpointEncryptionSecretType")`: AES_128_KEY |
/// AES_192_KEY | AES_256_KEY | SRT_PASSPHRASE) — the kind of secret a STANDARD endpoint's
/// protocol configuration names. The only secret such a configuration carries is an SRT
/// `EncryptionPassphrase`, so that is the type reported for it.
pub const ENDPOINT_ENCRYPTION_SECRET_TYPE_SRT_PASSPHRASE: &str = "SRT_PASSPHRASE";

/// The `SourceEndpointProtocol` enum the model declares
/// (`smithy_query(query="shape",shape="SourceEndpointProtocol")`: RTP | RIST | SRT_CALLER |
/// SRT_LISTENER) and the `DestinationEndpointProtocol` enum, which declares the same four.
///
/// The protocol a STANDARD endpoint uses IS the variant of its protocol configuration, so
/// these are the values [`StandardEndpointProtocolVariant`] maps a configuration onto — the
/// endpoint-side counterpart of [`RouterInputProtocolVariant`].
pub const ENDPOINT_PROTOCOL_RTP: &str = "RTP";
/// See [`ENDPOINT_PROTOCOL_RTP`].
pub const ENDPOINT_PROTOCOL_RIST: &str = "RIST";
/// See [`ENDPOINT_PROTOCOL_RTP`].
pub const ENDPOINT_PROTOCOL_SRT_CALLER: &str = "SRT_CALLER";
/// See [`ENDPOINT_PROTOCOL_RTP`].
pub const ENDPOINT_PROTOCOL_SRT_LISTENER: &str = "SRT_LISTENER";

/// The networking types an endpoint's networking configuration declares
/// (`smithy_query(query="shape",shape="SourceEndpointNetworkingType")` and
/// `…shape="DestinationEndpointNetworkingType"`: PUBLIC | VPC). Like the protocol, the
/// networking type IS the variant of the networking configuration the request carried.
pub const ENDPOINT_NETWORKING_TYPE_PUBLIC: &str = "PUBLIC";
/// See [`ENDPOINT_NETWORKING_TYPE_PUBLIC`].
pub const ENDPOINT_NETWORKING_TYPE_VPC: &str = "VPC";

/// The ceiling on how many source endpoints this store holds, and the same for destination
/// endpoints ([`MAX_DESTINATION_ENDPOINTS`]).
///
/// The same bound, for the same reason, as [`MAX_ROUTER_INPUTS`]: nothing evicts an endpoint
/// and GetSourceEndpoint must still answer what the register created, so the register refuses
/// once the store is full — with the modelled
/// `SourceEndpointServiceQuotaExceededException` (HTTP 420), which the model declares on
/// RegisterSourceEndpoint alone ("the request would cause you to exceed a service quota for
/// source endpoints"). The number is this emulator's own bound, not a published AWS default.
pub const MAX_SOURCE_ENDPOINTS: usize = 1_000;
/// See [`MAX_SOURCE_ENDPOINTS`].
pub const MAX_DESTINATION_ENDPOINTS: usize = 1_000;

/// The resource fragment of a source endpoint ARN: `sourceEndpoint:<id>`, with the id
/// [`router_resource_id`] mints.
///
/// The modelled `SourceEndpointArn` pattern
/// (`smithy_query(query="shape",shape="SourceEndpointArn")`:
/// `^arn:(aws[a-zA-Z-]*):mediaconnect:[a-z0-9-]+:[0-9]{12}:sourceEndpoint:[a-z0-9]{12}$`) is
/// the same shape as every router resource's, so the fragment and the id are built through
/// the same two helpers rather than through a second spelling of them.
pub fn source_endpoint_resource_fragment(id: &str) -> String {
    router_resource_fragment("sourceEndpoint", id)
}

/// The resource fragment of a destination endpoint ARN: `destinationEndpoint:<id>`. See
/// [`source_endpoint_resource_fragment`].
pub fn destination_endpoint_resource_fragment(id: &str) -> String {
    router_resource_fragment("destinationEndpoint", id)
}

/// Whether `arn` is a source endpoint ARN this service could have minted — the modelled
/// `SourceEndpointArn` constraint, through the one encoding
/// [`is_mintable_router_resource_arn`] every twelve-character-id ARN of this service is
/// checked by.
pub fn is_mintable_source_endpoint_arn(arn: &str) -> bool {
    is_mintable_router_resource_arn(arn, "sourceEndpoint")
}

/// Whether `arn` is a destination endpoint ARN this service could have minted. See
/// [`is_mintable_source_endpoint_arn`].
pub fn is_mintable_destination_endpoint_arn(arn: &str) -> bool {
    is_mintable_router_resource_arn(arn, "destinationEndpoint")
}

/// The `SourceEndpointType` of an endpoint configured by `configuration` — the variant of
/// the configuration union, which is what the type is.
pub fn source_endpoint_type(configuration: &SourceEndpointConfiguration) -> &'static str {
    match configuration {
        SourceEndpointConfiguration::Standard(_) => SOURCE_ENDPOINT_TYPE_STANDARD,
        SourceEndpointConfiguration::RouterOutput(_) => SOURCE_ENDPOINT_TYPE_ROUTER_OUTPUT,
    }
}

/// The `DestinationEndpointType` of an endpoint configured by `configuration`. See
/// [`source_endpoint_type`].
pub fn destination_endpoint_type(
    configuration: &DestinationEndpointConfiguration,
) -> &'static str {
    match configuration {
        DestinationEndpointConfiguration::Standard(_) => DESTINATION_ENDPOINT_TYPE_STANDARD,
        DestinationEndpointConfiguration::RouterInput(_) => DESTINATION_ENDPOINT_TYPE_ROUTER_INPUT,
    }
}

/// The ARN of the router output a source endpoint's configuration projects, or `None` for a
/// STANDARD endpoint, which projects none.
pub fn source_endpoint_router_output_arn(
    configuration: &SourceEndpointConfiguration,
) -> Option<&str> {
    match configuration {
        SourceEndpointConfiguration::RouterOutput(router_output) => {
            Some(router_output.router_output_arn.as_str())
        }
        SourceEndpointConfiguration::Standard(_) => None,
    }
}

/// The ARN of the router input a destination endpoint's configuration projects, or `None`
/// for a STANDARD endpoint. See [`source_endpoint_router_output_arn`].
pub fn destination_endpoint_router_input_arn(
    configuration: &DestinationEndpointConfiguration,
) -> Option<&str> {
    match configuration {
        DestinationEndpointConfiguration::RouterInput(router_input) => {
            Some(router_input.router_input_arn.as_str())
        }
        DestinationEndpointConfiguration::Standard(_) => None,
    }
}

/// The protocol one STANDARD endpoint protocol configuration configures.
///
/// Both endpoint-side protocol configuration unions carry one variant per protocol they
/// admit, so the protocol such an endpoint uses IS its variant, named by the
/// `SourceEndpointProtocol` / `DestinationEndpointProtocol` enums. This trait is the crate's
/// one mapping between the two on the endpoint side — the counterpart of
/// [`RouterInputProtocolVariant`] on the router side — so the normalisation below derives the
/// `Protocol` it stores from it.
pub trait StandardEndpointProtocolVariant {
    /// The protocol value this protocol configuration configures.
    fn protocol(&self) -> &'static str;
}

impl StandardEndpointProtocolVariant for StandardSourceEndpointProtocolConfiguration {
    fn protocol(&self) -> &'static str {
        match self {
            Self::Rtp(_) => ENDPOINT_PROTOCOL_RTP,
            Self::Rist(_) => ENDPOINT_PROTOCOL_RIST,
            Self::SrtCaller(_) => ENDPOINT_PROTOCOL_SRT_CALLER,
            Self::SrtListener(_) => ENDPOINT_PROTOCOL_SRT_LISTENER,
        }
    }
}

impl StandardEndpointProtocolVariant for StandardDestinationEndpointProtocolConfiguration {
    fn protocol(&self) -> &'static str {
        match self {
            Self::Rtp(_) => ENDPOINT_PROTOCOL_RTP,
            Self::Rist(_) => ENDPOINT_PROTOCOL_RIST,
            Self::SrtCaller(_) => ENDPOINT_PROTOCOL_SRT_CALLER,
            Self::SrtListener(_) => ENDPOINT_PROTOCOL_SRT_LISTENER,
        }
    }
}

/// The networking type one STANDARD source endpoint networking configuration declares — its
/// union variant, which is what the type is.
pub fn source_endpoint_networking_type(
    configuration: &StandardSourceEndpointNetworkingConfiguration,
) -> &'static str {
    match configuration {
        StandardSourceEndpointNetworkingConfiguration::Public(_) => ENDPOINT_NETWORKING_TYPE_PUBLIC,
        StandardSourceEndpointNetworkingConfiguration::Vpc(_) => ENDPOINT_NETWORKING_TYPE_VPC,
    }
}

/// The networking type one STANDARD destination endpoint networking configuration declares.
/// See [`source_endpoint_networking_type`].
pub fn destination_endpoint_networking_type(
    configuration: &StandardDestinationEndpointNetworkingConfiguration,
) -> &'static str {
    match configuration {
        StandardDestinationEndpointNetworkingConfiguration::Public(_) => {
            ENDPOINT_NETWORKING_TYPE_PUBLIC
        }
        StandardDestinationEndpointNetworkingConfiguration::Vpc(_) => ENDPOINT_NETWORKING_TYPE_VPC,
    }
}

/// Why a declared value and the configuration it describes disagree, or `None` when they
/// agree.
///
/// A STANDARD endpoint's `Protocol` and `NetworkingType` are each implied by the variant of
/// the configuration union beside them, so a request that names a different one is refused
/// rather than stored self-contradicting — the rule
/// [`normalized_router_input_configuration`] applies to a router input's `Protocol`, stated
/// once here so both endpoint kinds and both members are judged by it.
fn declared_value_rejection(member: &str, declared: Option<&str>, configured: &str) -> Option<String> {
    let named = declared.filter(|value| !value.is_empty())?;
    (named != configured).then(|| {
        format!(
            "Configuration sets a {configured} configuration, but {member} names {named}."
        )
    })
}

/// The `SourceEndpointConfiguration` a request's configuration is STORED as, or the detail of
/// why it cannot be stored as one.
///
/// A STANDARD endpoint's `Protocol` and `SourceNetworkingType` are implied by the variants of
/// its required `ProtocolConfiguration` and `SourceNetworkingConfiguration`, so the stored
/// configuration reports what those configure and a request naming something else is refused
/// ([`declared_value_rejection`]). A ROUTER OUTPUT configuration carries neither member, so
/// it is stored as it arrived. Every operation that stores a source endpoint configuration
/// (RegisterSourceEndpoint, UpdateSourceEndpoint) normalises it HERE, so no second spelling
/// can drift from this one.
pub fn normalized_source_endpoint_configuration(
    configuration: SourceEndpointConfiguration,
) -> Result<SourceEndpointConfiguration, String> {
    match configuration {
        SourceEndpointConfiguration::Standard(standard) => {
            let protocol = standard.protocol_configuration.protocol();
            let networking = source_endpoint_networking_type(&standard.source_networking_configuration);
            if let Some(rejection) =
                declared_value_rejection("Protocol", standard.protocol.as_deref(), protocol)
            {
                return Err(rejection);
            }
            if let Some(rejection) = declared_value_rejection(
                "SourceNetworkingType",
                standard.source_networking_type.as_deref(),
                networking,
            ) {
                return Err(rejection);
            }
            Ok(SourceEndpointConfiguration::Standard(
                StandardSourceEndpointConfiguration {
                    protocol: Some(protocol.to_string()),
                    source_networking_type: Some(networking.to_string()),
                    ..standard
                },
            ))
        }
        other => Ok(other),
    }
}

/// The `DestinationEndpointConfiguration` a request's configuration is STORED as, or the
/// detail of why it cannot be stored as one — the destination-side counterpart of
/// [`normalized_source_endpoint_configuration`].
pub fn normalized_destination_endpoint_configuration(
    configuration: DestinationEndpointConfiguration,
) -> Result<DestinationEndpointConfiguration, String> {
    match configuration {
        DestinationEndpointConfiguration::Standard(standard) => {
            let protocol = standard.protocol_configuration.protocol();
            let networking =
                destination_endpoint_networking_type(&standard.destination_networking_configuration);
            if let Some(rejection) =
                declared_value_rejection("Protocol", standard.protocol.as_deref(), protocol)
            {
                return Err(rejection);
            }
            if let Some(rejection) = declared_value_rejection(
                "DestinationNetworkingType",
                standard.destination_networking_type.as_deref(),
                networking,
            ) {
                return Err(rejection);
            }
            Ok(DestinationEndpointConfiguration::Standard(
                StandardDestinationEndpointConfiguration {
                    protocol: Some(protocol.to_string()),
                    destination_networking_type: Some(networking.to_string()),
                    ..standard
                },
            ))
        }
        other => Ok(other),
    }
}

/// The endpoint encryption a Secrets Manager secret names, as the `EndpointEncryptionType` /
/// `EndpointEncryptionConfiguration` pair an endpoint reports.
///
/// A STANDARD endpoint holds its key material as an SRT `EncryptionPassphrase` — a secret in
/// Secrets Manager — so an endpoint whose protocol configuration carries one reports the
/// `SECRETS_MANAGER` type over that secret, and one that carries none reports no encryption
/// at all (both members are optional).
fn endpoint_encryption_of_secret(
    secret: Option<&EndpointEncryptionSecretConfiguration>,
) -> (Option<String>, Option<EndpointEncryptionConfiguration>) {
    match secret {
        Some(secret) => (
            Some(ENDPOINT_ENCRYPTION_TYPE_SECRETS_MANAGER.to_string()),
            Some(EndpointEncryptionConfiguration::SecretsManager(
                SecretsManagerEndpointEncryptionConfiguration {
                    encryption_secret_type: Some(
                        ENDPOINT_ENCRYPTION_SECRET_TYPE_SRT_PASSPHRASE.to_string(),
                    ),
                    encryption_secret: secret.clone(),
                },
            )),
        ),
        None => (None, None),
    }
}

/// The `EndpointEncryptionType` that matches the key configuration `configuration` — the
/// variant of the union, which is what the type names.
pub fn endpoint_encryption_of_configuration(
    configuration: &EndpointEncryptionConfiguration,
) -> &'static str {
    match configuration {
        EndpointEncryptionConfiguration::SecretsManager(_) => {
            ENDPOINT_ENCRYPTION_TYPE_SECRETS_MANAGER
        }
        EndpointEncryptionConfiguration::Automatic(_) => ENDPOINT_ENCRYPTION_TYPE_AUTOMATIC,
    }
}

/// The endpoint encryption a ROUTER resource's endpoint configuration carries, as the pair
/// the endpoint projecting it reports.
///
/// `DestinationEndpointRouterInputConfiguration$SourceTransitDecryption` is "the type of
/// transit decryption applied to the source content that this router input receives", which
/// is the very thing `DestinationEndpoint$DecryptionType` /
/// `DestinationEndpoint$DecryptionConfiguration` report for that endpoint — so the endpoint
/// reports the ROUTER record's configuration rather than a copy of it, and the TYPE is
/// resolved from the key configuration actually carried
/// ([`endpoint_encryption_of_configuration`]) rather than from the declared value beside it,
/// so the two cannot contradict each other.
fn endpoint_encryption_of_transit(
    configuration: &EndpointEncryptionConfiguration,
) -> (Option<String>, Option<EndpointEncryptionConfiguration>) {
    (
        Some(endpoint_encryption_of_configuration(configuration).to_string()),
        Some(configuration.clone()),
    )
}

/// A connection-state change the clock owes an endpoint: at `due_at` the endpoint settles,
/// having released the peer `release` names.
///
/// A plain [`PendingStatus`] is not enough on this side, because the state a disconnect
/// settles into depends on what is left: a source endpoint connected to two destinations that
/// releases one is still CONNECTED. So the record carries the peer the accepted change
/// RELEASES and the settled state is DERIVED from the associations that remain
/// ([`StoredSourceEndpoint::settle`]).
#[derive(Debug, Clone)]
pub struct PendingEndpointConnection {
    /// The peer ARN the accepted change releases once it falls due, or `None` for a connect,
    /// which releases nothing.
    pub release: Option<String>,
    /// The instant from which the change is owed.
    pub due_at: SystemTime,
}

/// A source endpoint, as the service holds it between calls. Every source endpoint
/// operation's response is computed from this record.
///
/// Keyed in the store by its own ARN, which is what every source endpoint operation addresses
/// one by (`@httpLabel Arn`, and the `Arns` BatchGetSourceEndpoint reads them by) and which
/// carries the endpoint's generated id, so two endpoints that share a name are still distinct
/// resources.
#[derive(Debug, Clone)]
pub struct StoredSourceEndpoint {
    /// `SourceEndpoint$Arn` — the endpoint's identity, and the key of
    /// [`ComAmazonawsMediaconnectMediaconnectState::source_endpoints`].
    pub arn: String,
    /// `SourceEndpoint$Id`: "the unique identifier of the source endpoint" — the id segment
    /// of [`Self::arn`] ([`router_resource_id`]).
    pub id: String,
    /// `SourceEndpoint$Name`, derived ONCE as the endpoint is registered: the `Name` a
    /// STANDARD configuration carries, or the name of the router output a ROUTER OUTPUT
    /// configuration projects ([`ComAmazonawsMediaconnectMediaconnectState::source_endpoint_name`]).
    pub name: String,
    /// `SourceEndpoint$Description`. Required on the resource and optional on the request, so
    /// an endpoint registered without one holds the empty string — a value the member's own
    /// length constraint (0..1000) admits.
    pub description: String,
    pub region_name: String,
    /// The configuration the register stored, normalised by
    /// [`normalized_source_endpoint_configuration`]. Its union variant is what
    /// [`source_endpoint_type`] reports.
    pub configuration: SourceEndpointConfiguration,
    /// `SourceEndpoint$Tags`, as the register set them. Ordered, so the record has one stable
    /// reading. No tag operation of this service reaches them: a global tag call "supports the
    /// following global resources: router inputs, router outputs and router network
    /// interfaces" (`smithy_query(query="doc",shape="TagGlobalResource")`), and an endpoint is
    /// none of those.
    pub tags: BTreeMap<String, String>,
    /// The `@idempotencyToken` of the register that minted this endpoint
    /// (`RegisterSourceEndpointRequest$ClientToken`), or `None` when the request carried none:
    /// a register replaying a token this store already holds returns THIS record instead of
    /// minting a second one.
    pub client_token: Option<String>,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
    /// `SourceEndpoint$RegistrationState` — see
    /// [`ENDPOINT_REGISTRATION_STATE_REGISTERING`].
    pub registration_state: String,
    /// The registration-state change the clock owes, if any.
    pub pending_registration: Option<PendingStatus>,
    /// `SourceEndpoint$ConnectionState` — see [`ENDPOINT_CONNECTION_STATE_CONNECTED`].
    pub connection_state: String,
    /// The connection-state change the clock owes, if any. See
    /// [`PendingEndpointConnection`].
    pub pending_connection: Option<PendingEndpointConnection>,
    /// `SourceEndpoint$ConnectedDestinations`: "the ARNs of the destination endpoints that are
    /// connected to the source endpoint" — recorded by ConnectEndpoints and released by
    /// DisconnectEndpoints. Ordered, so the list has one stable reading.
    pub connected_destinations: BTreeSet<String>,
    /// When the record stops existing, or `None` while the endpoint is not being
    /// deregistered. See [`ENDPOINT_REGISTRATION_STATE_DEREGISTERING`].
    pub removal_due_at: Option<SystemTime>,
}

impl StoredSourceEndpoint {
    /// Materialise the registration and connection changes the clock already made due.
    ///
    /// As for a router input (see [`StoredRouterInput::settle`]) these are the only writes a
    /// reporting operation performs: each was owed at its own instant whether or not anybody
    /// called.
    pub fn settle(&mut self, now: SystemTime) {
        if let Some(pending) = self.pending_registration.take() {
            if now >= pending.due_at {
                self.registration_state = pending.status;
            } else {
                self.pending_registration = Some(pending);
            }
        }
        if let Some(pending) = self.pending_connection.take() {
            if now >= pending.due_at {
                if let Some(released) = pending.release {
                    self.connected_destinations.remove(&released);
                }
                self.connection_state = self.settled_connection_state().to_string();
            } else {
                self.pending_connection = Some(pending);
            }
        }
    }

    /// The connection state this endpoint is settled in: CONNECTED exactly while it holds a
    /// connected destination, DISCONNECTED otherwise.
    fn settled_connection_state(&self) -> &'static str {
        if self.connected_destinations.is_empty() {
            ENDPOINT_CONNECTION_STATE_DISCONNECTED
        } else {
            ENDPOINT_CONNECTION_STATE_CONNECTED
        }
    }

    /// Enter `transient` now and owe the settled connection state — with `release` released —
    /// once [`TRANSITION_SPAN`] has passed.
    ///
    /// ConnectEndpoints and DisconnectEndpoints both answer `202 Accepted`, so the change is
    /// not in effect the instant they answer; a caller reading the endpoint straight after
    /// either call still sees it in flight. The change is a change to the record, so
    /// `updated_at` moves with it as it does for every other mutation.
    pub fn begin_connection_change(
        &mut self,
        transient: &str,
        release: Option<String>,
        now: SystemTime,
    ) {
        self.connection_state = transient.to_string();
        self.pending_connection = Some(PendingEndpointConnection {
            release,
            due_at: now + TRANSITION_SPAN,
        });
        self.updated_at = now;
    }

    /// Enter `DEREGISTERING` now and owe the record's removal once [`TRANSITION_SPAN`] has
    /// passed — the deregistration counterpart of [`Self::begin_connection_change`], and the
    /// endpoint spelling of [`StoredRouterInput::begin_deletion`]. The deregistration
    /// supersedes the registration change that was owed before it, so the state the accepted
    /// call reported is the state every later read answers until the record stops existing.
    pub fn begin_deregistration(&mut self, now: SystemTime) {
        self.registration_state = ENDPOINT_REGISTRATION_STATE_DEREGISTERING.to_string();
        self.pending_registration = None;
        self.removal_due_at = Some(now + TRANSITION_SPAN);
        self.updated_at = now;
    }

    /// Whether this endpoint is already on its way out: a deregistration has been accepted for
    /// it, so it is not one a later call can still connect or reconfigure.
    pub fn is_deregistering(&self) -> bool {
        self.removal_due_at.is_some()
    }

    /// Whether the clock has made this endpoint's removal due at `now`.
    pub fn is_removal_due(&self, now: SystemTime) -> bool {
        self.removal_due_at.is_some_and(|due_at| now >= due_at)
    }

    /// `SourceEndpoint$Messages`: "the status messages for the source endpoint".
    ///
    /// Nothing in this emulator records a message about an endpoint it serves, so the required
    /// list is empty — the same reading, for the same reason, as
    /// [`StoredRouterInput::messages`]. `ListedSourceEndpoint$MessageCount` counts THIS list,
    /// so the two reads cannot disagree about how many messages an endpoint has.
    pub fn messages(&self) -> Vec<SourceEndpointMessage> {
        Vec::new()
    }
}

/// A destination endpoint, as the service holds it between calls — the destination-side
/// counterpart of [`StoredSourceEndpoint`], which documents every member they share.
///
/// The one structural difference is the connection: `DestinationEndpoint$ConnectedSource` is
/// a single ARN while `SourceEndpoint$ConnectedDestinations` is a list, so a destination
/// endpoint is connected to at most one source endpoint and a source endpoint can feed
/// several destinations.
#[derive(Debug, Clone)]
pub struct StoredDestinationEndpoint {
    pub arn: String,
    pub id: String,
    pub name: String,
    pub description: String,
    pub region_name: String,
    pub configuration: DestinationEndpointConfiguration,
    pub tags: BTreeMap<String, String>,
    pub client_token: Option<String>,
    pub created_at: SystemTime,
    pub updated_at: SystemTime,
    pub registration_state: String,
    pub pending_registration: Option<PendingStatus>,
    pub connection_state: String,
    pub pending_connection: Option<PendingEndpointConnection>,
    /// `DestinationEndpoint$ConnectedSource`: "the ARN of the source endpoint that is
    /// connected to the destination endpoint", or `None` while none is.
    pub connected_source: Option<String>,
    pub removal_due_at: Option<SystemTime>,
}

impl StoredDestinationEndpoint {
    /// Materialise the registration and connection changes the clock already made due. See
    /// [`StoredSourceEndpoint::settle`].
    pub fn settle(&mut self, now: SystemTime) {
        if let Some(pending) = self.pending_registration.take() {
            if now >= pending.due_at {
                self.registration_state = pending.status;
            } else {
                self.pending_registration = Some(pending);
            }
        }
        if let Some(pending) = self.pending_connection.take() {
            if now >= pending.due_at {
                if let Some(released) = pending.release {
                    if self.connected_source.as_deref() == Some(released.as_str()) {
                        self.connected_source = None;
                    }
                }
                self.connection_state = self.settled_connection_state().to_string();
            } else {
                self.pending_connection = Some(pending);
            }
        }
    }

    /// The connection state this endpoint is settled in: CONNECTED exactly while a source
    /// endpoint is connected to it.
    fn settled_connection_state(&self) -> &'static str {
        if self.connected_source.is_some() {
            ENDPOINT_CONNECTION_STATE_CONNECTED
        } else {
            ENDPOINT_CONNECTION_STATE_DISCONNECTED
        }
    }

    /// See [`StoredSourceEndpoint::begin_connection_change`].
    pub fn begin_connection_change(
        &mut self,
        transient: &str,
        release: Option<String>,
        now: SystemTime,
    ) {
        self.connection_state = transient.to_string();
        self.pending_connection = Some(PendingEndpointConnection {
            release,
            due_at: now + TRANSITION_SPAN,
        });
        self.updated_at = now;
    }

    /// See [`StoredSourceEndpoint::begin_deregistration`].
    pub fn begin_deregistration(&mut self, now: SystemTime) {
        self.registration_state = ENDPOINT_REGISTRATION_STATE_DEREGISTERING.to_string();
        self.pending_registration = None;
        self.removal_due_at = Some(now + TRANSITION_SPAN);
        self.updated_at = now;
    }

    /// See [`StoredSourceEndpoint::is_deregistering`].
    pub fn is_deregistering(&self) -> bool {
        self.removal_due_at.is_some()
    }

    /// See [`StoredSourceEndpoint::is_removal_due`].
    pub fn is_removal_due(&self, now: SystemTime) -> bool {
        self.removal_due_at.is_some_and(|due_at| now >= due_at)
    }

    /// See [`StoredSourceEndpoint::messages`].
    pub fn messages(&self) -> Vec<DestinationEndpointMessage> {
        Vec::new()
    }
}

/// The `EndpointLifecycle` an endpoint projecting a router resource reports, for the
/// `EndpointLifecycleManagement` that resource's configuration declares.
///
/// Who manages an endpoint's lifecycle is stated by the ROUTER resource the endpoint projects
/// — `DestinationEndpointRouterInputConfiguration$EndpointLifecycleManagement` is "the entity
/// that manages the lifecycle of the associated destination endpoint" — so the endpoint
/// reports that record's answer rather than a second copy of it. A STANDARD endpoint projects
/// no router resource: it is an external peer the CALLER registered and keeps, which is what
/// `UNMANAGED` names.
fn endpoint_lifecycle_of(declared_lifecycle: Option<&str>) -> String {
    declared_lifecycle
        .unwrap_or(ENDPOINT_LIFECYCLE_UNMANAGED)
        .to_string()
}

/// The address and the ingest port a STANDARD destination endpoint's protocol configuration
/// RECEIVES on, as the connection details of a source endpoint connected to it report them.
///
/// Every push protocol carries a `DestinationAddress` and a `DestinationIngestPort`; an SRT
/// CALLER destination carries only a `SourceListenerPort`, because a caller dials the source
/// instead of being sent to — so there is no ingest address to report for one.
fn destination_endpoint_ingest_address(
    configuration: &DestinationEndpointConfiguration,
) -> (Option<String>, Option<i32>) {
    let DestinationEndpointConfiguration::Standard(standard) = configuration else {
        return (None, None);
    };
    match &standard.protocol_configuration {
        StandardDestinationEndpointProtocolConfiguration::Rtp(rtp) => (
            Some(rtp.destination_address.clone()),
            Some(rtp.destination_ingest_port),
        ),
        StandardDestinationEndpointProtocolConfiguration::Rist(rist) => (
            Some(rist.destination_address.clone()),
            Some(rist.destination_ingest_port),
        ),
        StandardDestinationEndpointProtocolConfiguration::SrtListener(listener) => (
            Some(listener.destination_address.clone()),
            Some(listener.destination_ingest_port),
        ),
        StandardDestinationEndpointProtocolConfiguration::SrtCaller(_) => (None, None),
    }
}

/// The address and the listener port a STANDARD source endpoint's protocol configuration
/// OFFERS, as the connection details of a destination endpoint connected to it report them.
///
/// An SRT LISTENER source waits to be dialled, so it is the one protocol configuration that
/// names a source address and a listener port; the others are reached at the destination's own
/// ingest address ([`destination_endpoint_ingest_address`]), so they offer none.
fn source_endpoint_listener_address(
    configuration: &SourceEndpointConfiguration,
) -> (Option<String>, Option<i32>) {
    let SourceEndpointConfiguration::Standard(standard) = configuration else {
        return (None, None);
    };
    match &standard.protocol_configuration {
        StandardSourceEndpointProtocolConfiguration::SrtListener(listener) => (
            Some(listener.source_address.clone()),
            Some(listener.source_listener_port),
        ),
        StandardSourceEndpointProtocolConfiguration::Rtp(_)
        | StandardSourceEndpointProtocolConfiguration::Rist(_)
        | StandardSourceEndpointProtocolConfiguration::SrtCaller(_) => (None, None),
    }
}

/// The SRT passphrase secret a STANDARD source endpoint's protocol configuration carries, or
/// `None` for a configuration that carries none.
fn source_endpoint_secret(
    configuration: &SourceEndpointConfiguration,
) -> Option<&EndpointEncryptionSecretConfiguration> {
    let SourceEndpointConfiguration::Standard(standard) = configuration else {
        return None;
    };
    match &standard.protocol_configuration {
        StandardSourceEndpointProtocolConfiguration::SrtListener(listener) => {
            listener.encryption_passphrase.as_ref()
        }
        StandardSourceEndpointProtocolConfiguration::SrtCaller(caller) => {
            caller.encryption_passphrase.as_ref()
        }
        StandardSourceEndpointProtocolConfiguration::Rtp(_)
        | StandardSourceEndpointProtocolConfiguration::Rist(_) => None,
    }
}

/// The SRT passphrase secret a STANDARD destination endpoint's protocol configuration carries.
/// See [`source_endpoint_secret`].
fn destination_endpoint_secret(
    configuration: &DestinationEndpointConfiguration,
) -> Option<&EndpointEncryptionSecretConfiguration> {
    let DestinationEndpointConfiguration::Standard(standard) = configuration else {
        return None;
    };
    match &standard.protocol_configuration {
        StandardDestinationEndpointProtocolConfiguration::SrtListener(listener) => {
            listener.encryption_passphrase.as_ref()
        }
        StandardDestinationEndpointProtocolConfiguration::SrtCaller(caller) => {
            caller.encryption_passphrase.as_ref()
        }
        StandardDestinationEndpointProtocolConfiguration::Rtp(_)
        | StandardDestinationEndpointProtocolConfiguration::Rist(_) => None,
    }
}

impl ComAmazonawsMediaconnectMediaconnectState {
    /// The source endpoint `arn` addresses, with everything the clock already made due
    /// materialised first — the changes it owes, and the removal of an endpoint whose
    /// deregistration has come due, which is why an endpoint the clock has already taken away
    /// is `None` here.
    ///
    /// The one lookup every source endpoint operation resolves an `@httpLabel` ARN through, so
    /// one request can never see a state another request would not — the endpoint spelling of
    /// [`Self::router_input_mut`].
    pub fn source_endpoint_mut(
        &mut self,
        arn: &str,
        now: SystemTime,
    ) -> Option<&mut StoredSourceEndpoint> {
        self.settle_due_transitions(now);
        self.source_endpoints.get_mut(arn)
    }

    /// The destination endpoint `arn` addresses, settled first. See
    /// [`Self::source_endpoint_mut`].
    pub fn destination_endpoint_mut(
        &mut self,
        arn: &str,
        now: SystemTime,
    ) -> Option<&mut StoredDestinationEndpoint> {
        self.settle_due_transitions(now);
        self.destination_endpoints.get_mut(arn)
    }

    /// `SourceEndpoint$Name` for an endpoint configured by `configuration`.
    ///
    /// A STANDARD configuration carries the name the caller gave the endpoint. A ROUTER OUTPUT
    /// configuration carries none, because the endpoint is a projection of a router output the
    /// store already holds: the name is that output's, read from the output record. An ARN
    /// that resolves no router output has no name to take, which is what `None` reports — the
    /// register refuses such a configuration ([`Self::source_endpoint_configuration_rejection`]),
    /// so a STORED endpoint always had one.
    pub fn source_endpoint_name(
        &self,
        configuration: &SourceEndpointConfiguration,
    ) -> Option<String> {
        match configuration {
            SourceEndpointConfiguration::Standard(standard) => Some(standard.name.clone()),
            SourceEndpointConfiguration::RouterOutput(router_output) => self
                .router_outputs
                .get(&router_output.router_output_arn)
                .map(|stored| stored.name.clone()),
        }
    }

    /// `DestinationEndpoint$Name` for an endpoint configured by `configuration`. See
    /// [`Self::source_endpoint_name`].
    pub fn destination_endpoint_name(
        &self,
        configuration: &DestinationEndpointConfiguration,
    ) -> Option<String> {
        match configuration {
            DestinationEndpointConfiguration::Standard(standard) => Some(standard.name.clone()),
            DestinationEndpointConfiguration::RouterInput(router_input) => self
                .router_inputs
                .get(&router_input.router_input_arn)
                .map(|stored| stored.name.clone()),
        }
    }

    /// Why the source endpoint configuration `configuration` cannot be stored because a
    /// resource of THIS service it names does not exist, or `None` when its reference
    /// resolves.
    ///
    /// A ROUTER OUTPUT configuration names "the ARN of the router output that the source
    /// endpoint represents", so an endpoint cannot be registered over a router output the
    /// account does not hold: it would project nothing, and the association could never be
    /// read back from the output it claims. A STANDARD configuration names an EXTERNAL peer,
    /// which this store does not hold, so there is nothing here to resolve it against. Every
    /// operation that stores a source endpoint configuration resolves it HERE — the endpoint
    /// counterpart of [`Self::router_output_configuration_rejection`].
    pub fn source_endpoint_configuration_rejection(
        &self,
        configuration: &SourceEndpointConfiguration,
    ) -> Option<String> {
        let arn = source_endpoint_router_output_arn(configuration)?;
        (!self.router_outputs.contains_key(arn)).then(|| {
            unknown_resource_detail(
                "Configuration RouterOutput RouterOutputArn",
                arn,
                "router output",
            )
        })
    }

    /// Why the destination endpoint configuration `configuration` cannot be stored. See
    /// [`Self::source_endpoint_configuration_rejection`].
    pub fn destination_endpoint_configuration_rejection(
        &self,
        configuration: &DestinationEndpointConfiguration,
    ) -> Option<String> {
        let arn = destination_endpoint_router_input_arn(configuration)?;
        (!self.router_inputs.contains_key(arn)).then(|| {
            unknown_resource_detail(
                "Configuration RouterInput RouterInputArn",
                arn,
                "router input",
            )
        })
    }

    /// The ARNs of the destination endpoints that project the router input `router_input_arn`
    /// — `RouterInput$AssociatedDestinationEndpointArns`, "the ARNs of one or more destination
    /// endpoints that are associated with this router input".
    ///
    /// The relation lives on the ENDPOINT records (the `RouterInputArn` their configuration
    /// names), so it is gathered here rather than held a second time on the router input, where
    /// a register or deregister could leave it stale — the same reasoning as
    /// [`Self::routed_output_count`]. The member is absent, rather than an empty list, for an
    /// input no endpoint projects: it is optional, and an empty list would claim a relation
    /// that does not exist.
    pub fn destination_endpoint_arns_of_router_input(
        &self,
        router_input_arn: &str,
    ) -> Option<Vec<String>> {
        let arns: Vec<String> = self
            .destination_endpoints
            .values()
            .filter(|endpoint| {
                destination_endpoint_router_input_arn(&endpoint.configuration)
                    == Some(router_input_arn)
            })
            .map(|endpoint| endpoint.arn.clone())
            .collect();
        (!arns.is_empty()).then_some(arns)
    }

    /// The ARNs of the source endpoints that project the router output `router_output_arn` —
    /// `RouterOutput$AssociatedSourceEndpointArns`. See
    /// [`Self::destination_endpoint_arns_of_router_input`].
    pub fn source_endpoint_arns_of_router_output(
        &self,
        router_output_arn: &str,
    ) -> Option<Vec<String>> {
        let arns: Vec<String> = self
            .source_endpoints
            .values()
            .filter(|endpoint| {
                source_endpoint_router_output_arn(&endpoint.configuration)
                    == Some(router_output_arn)
            })
            .map(|endpoint| endpoint.arn.clone())
            .collect();
        (!arns.is_empty()).then_some(arns)
    }

    /// The `EndpointEncryptionType` / `EndpointEncryptionConfiguration` pair the source
    /// endpoint `stored` reports.
    ///
    /// A ROUTER OUTPUT endpoint reports the transit encryption the router output's own
    /// `SourceEndpointRouterOutputConfiguration` states for the content it sends
    /// ([`endpoint_encryption_of_transit`]); a STANDARD endpoint reports the Secrets Manager
    /// secret its protocol configuration names ([`endpoint_encryption_of_secret`]). An
    /// endpoint whose configuration states neither reports no encryption, which is what both
    /// optional members say about one.
    fn source_endpoint_encryption(
        &self,
        stored: &StoredSourceEndpoint,
    ) -> (Option<String>, Option<EndpointEncryptionConfiguration>) {
        match source_endpoint_router_output_arn(&stored.configuration) {
            Some(router_output_arn) => {
                let Some(RouterOutputConfiguration::SourceEndpoint(projected)) = self
                    .router_outputs
                    .get(router_output_arn)
                    .map(|router_output| &router_output.configuration)
                else {
                    return (None, None);
                };
                endpoint_encryption_of_transit(&projected.destination_transit_encryption)
            }
            None => endpoint_encryption_of_secret(source_endpoint_secret(&stored.configuration)),
        }
    }

    /// The `DecryptionType` / `DecryptionConfiguration` pair the destination endpoint `stored`
    /// reports. See [`Self::source_endpoint_encryption`].
    fn destination_endpoint_decryption(
        &self,
        stored: &StoredDestinationEndpoint,
    ) -> (Option<String>, Option<EndpointEncryptionConfiguration>) {
        match destination_endpoint_router_input_arn(&stored.configuration) {
            Some(router_input_arn) => {
                let Some(RouterInputConfiguration::DestinationEndpoint(projected)) = self
                    .router_inputs
                    .get(router_input_arn)
                    .map(|router_input| &router_input.configuration)
                else {
                    return (None, None);
                };
                endpoint_encryption_of_transit(&projected.source_transit_decryption)
            }
            None => {
                endpoint_encryption_of_secret(destination_endpoint_secret(&stored.configuration))
            }
        }
    }

    /// The `EndpointLifecycle` the source endpoint `stored` reports — the router output's
    /// answer for an endpoint that projects one, `UNMANAGED` for a STANDARD endpoint. See
    /// [`endpoint_lifecycle_of`].
    fn source_endpoint_lifecycle(&self, stored: &StoredSourceEndpoint) -> String {
        let declared = source_endpoint_router_output_arn(&stored.configuration)
            .and_then(|arn| self.router_outputs.get(arn))
            .and_then(|router_output| match &router_output.configuration {
                RouterOutputConfiguration::SourceEndpoint(projected) => {
                    Some(projected.endpoint_lifecycle_management.as_str())
                }
                _ => None,
            });
        endpoint_lifecycle_of(declared)
    }

    /// The `EndpointLifecycle` the destination endpoint `stored` reports. See
    /// [`Self::source_endpoint_lifecycle`].
    fn destination_endpoint_lifecycle(&self, stored: &StoredDestinationEndpoint) -> String {
        let declared = destination_endpoint_router_input_arn(&stored.configuration)
            .and_then(|arn| self.router_inputs.get(arn))
            .and_then(|router_input| match &router_input.configuration {
                RouterInputConfiguration::DestinationEndpoint(projected) => {
                    Some(projected.endpoint_lifecycle_management.as_str())
                }
                _ => None,
            });
        endpoint_lifecycle_of(declared)
    }

    /// The Availability Zone the source endpoint `stored` is located in, or `None` when the
    /// service knows of none.
    ///
    /// A ROUTER OUTPUT endpoint is located where the router output it projects is, which that
    /// record reports for every output. A STANDARD endpoint is an external peer: no request
    /// member names a zone for one and this emulator resolves no subnet to a zone, so the
    /// optional member stays absent rather than reporting a zone nothing placed it in. The
    /// zone ID is absent for every endpoint, for the same reason: the account-specific
    /// mapping from a zone name to its ID is not something this emulator holds.
    fn source_endpoint_availability_zone(&self, stored: &StoredSourceEndpoint) -> Option<String> {
        let arn = source_endpoint_router_output_arn(&stored.configuration)?;
        self.router_outputs
            .get(arn)
            .map(|router_output| router_output.availability_zone.clone())
    }

    /// The Availability Zone the destination endpoint `stored` is located in. See
    /// [`Self::source_endpoint_availability_zone`].
    fn destination_endpoint_availability_zone(
        &self,
        stored: &StoredDestinationEndpoint,
    ) -> Option<String> {
        let arn = destination_endpoint_router_input_arn(&stored.configuration)?;
        self.router_inputs
            .get(arn)
            .map(|router_input| router_input.availability_zone.clone())
    }

    /// `SourceEndpoint$AssociatedResourceDetails`: "the details of the resource that is
    /// associated with the source endpoint".
    ///
    /// A ROUTER OUTPUT endpoint is associated with a router output, so the details are that
    /// output's own name, maximum bitrate, state and messages, read from the output record —
    /// which is what makes this read agree with GetRouterOutput. A STANDARD endpoint is
    /// associated with no resource of this account, which is what the union's empty `Standard`
    /// member says.
    fn source_endpoint_associated_resource(
        &self,
        stored: &StoredSourceEndpoint,
    ) -> SourceEndpointAssociatedResourceDetails {
        let projected = source_endpoint_router_output_arn(&stored.configuration)
            .and_then(|arn| self.router_outputs.get(arn));
        match projected {
            Some(router_output) => SourceEndpointAssociatedResourceDetails::RouterOutput(
                RouterOutputSourceEndpointAssociatedResourceDetails {
                    name: router_output.name.clone(),
                    maximum_bitrate: router_output.maximum_bitrate,
                    state: router_output.state.clone(),
                    messages: router_output.messages.clone(),
                },
            ),
            None => SourceEndpointAssociatedResourceDetails::Standard(
                StandardSourceEndpointAssociatedResourceDetails {},
            ),
        }
    }

    /// `DestinationEndpoint$AssociatedResourceDetails`. See
    /// [`Self::source_endpoint_associated_resource`].
    fn destination_endpoint_associated_resource(
        &self,
        stored: &StoredDestinationEndpoint,
    ) -> DestinationEndpointAssociatedResourceDetails {
        let projected = destination_endpoint_router_input_arn(&stored.configuration)
            .and_then(|arn| self.router_inputs.get(arn));
        match projected {
            Some(router_input) => DestinationEndpointAssociatedResourceDetails::RouterInput(
                RouterInputDestinationEndpointAssociatedResourceDetails {
                    name: router_input.name.clone(),
                    maximum_bitrate: router_input.maximum_bitrate,
                    state: router_input.state.clone(),
                    messages: router_input.messages(),
                },
            ),
            None => DestinationEndpointAssociatedResourceDetails::Standard(
                StandardDestinationEndpointAssociatedResourceDetails {},
            ),
        }
    }

    /// `SourceEndpoint$ConnectionDetails`: "the connection details for the source endpoint" —
    /// what the service knows about the destination this endpoint's content reaches.
    ///
    /// Reported for an endpoint connected to EXACTLY ONE destination endpoint: the member is a
    /// single union value, so it describes one connection, and an endpoint that is connected to
    /// nothing, or that feeds several destinations, has no single connection for it to describe
    /// — which is what the optional member's absence says. Everything inside it is read off the
    /// PEER's record: the address and port that destination receives on
    /// ([`destination_endpoint_ingest_address`]), the decryption it applies and its own type.
    fn source_endpoint_connection_details(
        &self,
        stored: &StoredSourceEndpoint,
    ) -> Option<SourceEndpointConnectionDetails> {
        let [peer_arn] = stored
            .connected_destinations
            .iter()
            .collect::<Vec<&String>>()[..]
        else {
            return None;
        };
        let peer = self.destination_endpoints.get(peer_arn)?;
        let (decryption_type, decryption_configuration) =
            self.destination_endpoint_decryption(peer);
        let peer_type = Some(destination_endpoint_type(&peer.configuration).to_string());
        Some(match &stored.configuration {
            SourceEndpointConfiguration::Standard(_) => {
                let (address, port) = destination_endpoint_ingest_address(&peer.configuration);
                SourceEndpointConnectionDetails::Standard(StandardSourceEndpointConnectionDetails {
                    destination_ip_address: address,
                    destination_ingest_port: port,
                    destination_decryption_type: decryption_type,
                    destination_decryption_configuration: decryption_configuration,
                    destination_endpoint_type: peer_type,
                })
            }
            SourceEndpointConfiguration::RouterOutput(_) => {
                SourceEndpointConnectionDetails::RouterOutput(
                    RouterOutputSourceEndpointConnectionDetails {
                        destination_decryption_type: decryption_type,
                        destination_decryption_configuration: decryption_configuration,
                        destination_endpoint_type: peer_type,
                    },
                )
            }
        })
    }

    /// `DestinationEndpoint$ConnectionDetails` — what the service knows about the source this
    /// endpoint's content comes from. See [`Self::source_endpoint_connection_details`]; a
    /// destination endpoint is connected to at most one source endpoint, so the details are
    /// reported whenever it is connected at all.
    fn destination_endpoint_connection_details(
        &self,
        stored: &StoredDestinationEndpoint,
    ) -> Option<DestinationEndpointConnectionDetails> {
        let peer = self
            .source_endpoints
            .get(stored.connected_source.as_deref()?)?;
        let (encryption_type, encryption_configuration) = self.source_endpoint_encryption(peer);
        let peer_type = Some(source_endpoint_type(&peer.configuration).to_string());
        Some(match &stored.configuration {
            DestinationEndpointConfiguration::Standard(_) => {
                let (address, port) = source_endpoint_listener_address(&peer.configuration);
                DestinationEndpointConnectionDetails::Standard(
                    StandardDestinationEndpointConnectionDetails {
                        source_ip_address: address,
                        source_listener_port: port,
                        source_encryption_type: encryption_type,
                        source_encryption_configuration: encryption_configuration,
                        source_endpoint_type: peer_type,
                    },
                )
            }
            DestinationEndpointConfiguration::RouterInput(_) => {
                DestinationEndpointConnectionDetails::RouterInput(
                    RouterInputDestinationEndpointConnectionDetails {
                        source_encryption_type: encryption_type,
                        source_encryption_configuration: encryption_configuration,
                        source_endpoint_type: peer_type,
                    },
                )
            }
        })
    }

    /// The modelled `SourceEndpoint` the store holds for `arn`, or `None` when it holds none.
    ///
    /// The ONE projection every source endpoint operation answers from, so the register, the
    /// update, the two reads and the listing cannot disagree member for member. The caller
    /// materialises what the clock already made due first ([`Self::settle_due_transitions`]),
    /// as it does for a router resource.
    pub fn source_endpoint_projection(&self, arn: &str) -> Option<SourceEndpoint> {
        let stored = self.source_endpoints.get(arn)?;
        let (encryption_type, encryption_configuration) = self.source_endpoint_encryption(stored);
        Some(SourceEndpoint {
            name: stored.name.clone(),
            arn: stored.arn.clone(),
            id: stored.id.clone(),
            description: stored.description.clone(),
            region_name: stored.region_name.clone(),
            availability_zone: self.source_endpoint_availability_zone(stored),
            availability_zone_id: None,
            created_at: ::aws_smithy_types::DateTime::from(stored.created_at),
            updated_at: ::aws_smithy_types::DateTime::from(stored.updated_at),
            lifecycle_management: self.source_endpoint_lifecycle(stored),
            messages: stored.messages(),
            source_type: source_endpoint_type(&stored.configuration).to_string(),
            configuration: stored.configuration.clone(),
            resource_share_ownership: RESOURCE_SHARE_OWNERSHIP_OWNED.to_string(),
            resource_share_details: ResourceShareDetails::Owned(OwnedResourceShareDetails {
                share_state: RESOURCE_SHARE_STATE_UNSHARED.to_string(),
            }),
            registration_state: stored.registration_state.clone(),
            connection_state: stored.connection_state.clone(),
            connection_details: self.source_endpoint_connection_details(stored),
            connected_destinations: stored.connected_destinations.iter().cloned().collect(),
            encryption_type,
            encryption_configuration,
            associated_resource_details: self.source_endpoint_associated_resource(stored),
            tags: stored
                .tags
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        })
    }

    /// The modelled `ListedSourceEndpoint` summary for `stored` — what ListSourceEndpoints
    /// reports for it.
    ///
    /// The summary is a PROJECTION of the same record [`Self::source_endpoint_projection`]
    /// reports, so every member it shares with the full resource is the same value resolved the
    /// same way, and the members the summary does not declare (the configuration, the
    /// description, the connection details, the tags, the messages themselves, the encryption
    /// configuration and the associated resource's details) stay on the read side.
    pub fn listed_source_endpoint(&self, stored: &StoredSourceEndpoint) -> ListedSourceEndpoint {
        let (encryption_type, _) = self.source_endpoint_encryption(stored);
        ListedSourceEndpoint {
            name: stored.name.clone(),
            arn: stored.arn.clone(),
            id: stored.id.clone(),
            source_type: source_endpoint_type(&stored.configuration).to_string(),
            region_name: stored.region_name.clone(),
            availability_zone: self.source_endpoint_availability_zone(stored),
            availability_zone_id: None,
            created_at: ::aws_smithy_types::DateTime::from(stored.created_at),
            updated_at: ::aws_smithy_types::DateTime::from(stored.updated_at),
            lifecycle_management: self.source_endpoint_lifecycle(stored),
            // "The number of status messages for the source endpoint": the count of the
            // messages the record holds, which is what `SourceEndpoint$Messages` reports in
            // full ([`StoredSourceEndpoint::messages`]).
            message_count: i32::try_from(stored.messages().len()).unwrap_or(i32::MAX),
            resource_share_ownership: RESOURCE_SHARE_OWNERSHIP_OWNED.to_string(),
            resource_share_state: RESOURCE_SHARE_STATE_UNSHARED.to_string(),
            registration_state: stored.registration_state.clone(),
            connection_state: stored.connection_state.clone(),
            encryption_type,
            // "The number of destination endpoints that are connected to the source endpoint":
            // the length of the list `SourceEndpoint$ConnectedDestinations` reports in full.
            connected_destination_count: i32::try_from(stored.connected_destinations.len())
                .unwrap_or(i32::MAX),
            // "The ARN of the resource that is associated with the source endpoint" — the
            // router output a ROUTER OUTPUT endpoint projects, and nothing for a STANDARD one.
            associated_resource_arn: source_endpoint_router_output_arn(&stored.configuration)
                .map(ToString::to_string),
        }
    }

    /// The modelled `DestinationEndpoint` the store holds for `arn`. See
    /// [`Self::source_endpoint_projection`].
    pub fn destination_endpoint_projection(&self, arn: &str) -> Option<DestinationEndpoint> {
        let stored = self.destination_endpoints.get(arn)?;
        let (decryption_type, decryption_configuration) =
            self.destination_endpoint_decryption(stored);
        Some(DestinationEndpoint {
            name: stored.name.clone(),
            arn: stored.arn.clone(),
            id: stored.id.clone(),
            description: stored.description.clone(),
            region_name: stored.region_name.clone(),
            availability_zone: self.destination_endpoint_availability_zone(stored),
            availability_zone_id: None,
            created_at: ::aws_smithy_types::DateTime::from(stored.created_at),
            updated_at: ::aws_smithy_types::DateTime::from(stored.updated_at),
            lifecycle_management: self.destination_endpoint_lifecycle(stored),
            messages: stored.messages(),
            destination_type: destination_endpoint_type(&stored.configuration).to_string(),
            configuration: stored.configuration.clone(),
            resource_share_ownership: RESOURCE_SHARE_OWNERSHIP_OWNED.to_string(),
            resource_share_details: ResourceShareDetails::Owned(OwnedResourceShareDetails {
                share_state: RESOURCE_SHARE_STATE_UNSHARED.to_string(),
            }),
            registration_state: stored.registration_state.clone(),
            connection_details: self.destination_endpoint_connection_details(stored),
            connection_state: stored.connection_state.clone(),
            connected_source: stored.connected_source.clone(),
            decryption_type,
            decryption_configuration,
            associated_resource_details: self.destination_endpoint_associated_resource(stored),
            tags: stored
                .tags
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        })
    }

    /// The modelled `ListedDestinationEndpoint` summary for `stored`. See
    /// [`Self::listed_source_endpoint`].
    pub fn listed_destination_endpoint(
        &self,
        stored: &StoredDestinationEndpoint,
    ) -> ListedDestinationEndpoint {
        let (decryption_type, _) = self.destination_endpoint_decryption(stored);
        ListedDestinationEndpoint {
            name: stored.name.clone(),
            arn: stored.arn.clone(),
            id: stored.id.clone(),
            destination_type: destination_endpoint_type(&stored.configuration).to_string(),
            region_name: stored.region_name.clone(),
            availability_zone: self.destination_endpoint_availability_zone(stored),
            availability_zone_id: None,
            created_at: ::aws_smithy_types::DateTime::from(stored.created_at),
            updated_at: ::aws_smithy_types::DateTime::from(stored.updated_at),
            lifecycle_management: self.destination_endpoint_lifecycle(stored),
            message_count: i32::try_from(stored.messages().len()).unwrap_or(i32::MAX),
            resource_share_ownership: RESOURCE_SHARE_OWNERSHIP_OWNED.to_string(),
            resource_share_state: RESOURCE_SHARE_STATE_UNSHARED.to_string(),
            registration_state: stored.registration_state.clone(),
            connection_state: stored.connection_state.clone(),
            decryption_type,
            connected_source: stored.connected_source.clone(),
            associated_resource_arn: destination_endpoint_router_input_arn(&stored.configuration)
                .map(ToString::to_string),
        }
    }

    /// Record the connection between the destination endpoint `destination_arn` and the source
    /// endpoint `source_arn`, and owe both sides the connected state it settles into.
    ///
    /// The association is recorded on BOTH records at once — `ConnectedSource` on the
    /// destination, `ConnectedDestinations` on the source — so the two sides of one connection
    /// cannot disagree about it, and each side enters the non-terminal `CONNECTING` the call
    /// answers in ([`StoredSourceEndpoint::begin_connection_change`]).
    pub fn connect_endpoints(&mut self, destination_arn: &str, source_arn: &str, now: SystemTime) {
        if let Some(destination) = self.destination_endpoints.get_mut(destination_arn) {
            destination.connected_source = Some(source_arn.to_string());
            destination.begin_connection_change(
                ENDPOINT_CONNECTION_STATE_CONNECTING,
                None,
                now,
            );
        }
        if let Some(source) = self.source_endpoints.get_mut(source_arn) {
            source
                .connected_destinations
                .insert(destination_arn.to_string());
            source.begin_connection_change(ENDPOINT_CONNECTION_STATE_CONNECTING, None, now);
        }
    }

    /// Accept the disconnection of the destination endpoint `destination_arn` from the source
    /// endpoint `source_arn`: both sides enter `DISCONNECTING` and the association is released
    /// when the clock settles the change, not before — a caller reading either endpoint
    /// straight after the call still sees the connection going away. See
    /// [`Self::connect_endpoints`].
    pub fn disconnect_endpoints(
        &mut self,
        destination_arn: &str,
        source_arn: &str,
        now: SystemTime,
    ) {
        if let Some(destination) = self.destination_endpoints.get_mut(destination_arn) {
            destination.begin_connection_change(
                ENDPOINT_CONNECTION_STATE_DISCONNECTING,
                Some(source_arn.to_string()),
                now,
            );
        }
        if let Some(source) = self.source_endpoints.get_mut(source_arn) {
            source.begin_connection_change(
                ENDPOINT_CONNECTION_STATE_DISCONNECTING,
                Some(destination_arn.to_string()),
                now,
            );
        }
    }

    /// Register the destination endpoint MediaConnect MANAGES for the router input
    /// `router_input_arn`, and answer its ARN — or `None` when that input's configuration asks
    /// for no managed endpoint.
    ///
    /// `DestinationEndpointRouterInputConfiguration$EndpointLifecycleManagement` is "the entity
    /// that manages the lifecycle of the associated destination endpoint": under `MANAGED`
    /// MediaConnect manages it, so the create of such an input is what brings the endpoint into
    /// existence — without this, an input would report that MediaConnect manages an endpoint
    /// that does not exist. Under `UNMANAGED` the CALLER registers it
    /// (RegisterDestinationEndpoint), and an input configured any other way has no endpoint at
    /// all, which is what `None` reports.
    ///
    /// The endpoint is minted exactly as RegisterDestinationEndpoint mints one — in
    /// `REGISTERING`, disconnected, named after the resource it projects — and carries no
    /// `ClientToken`, because no request minted it. It is NOT counted against
    /// [`MAX_DESTINATION_ENDPOINTS`]: there is one managed endpoint per router input, so
    /// [`MAX_ROUTER_INPUTS`] already bounds how many this store can hold.
    ///
    /// `region` is the Region the ARN is minted in — the one the create was signed for, which
    /// is the Region every ARN this service mints carries.
    pub fn register_managed_destination_endpoint(
        &mut self,
        router_input_arn: &str,
        region: &str,
        now: SystemTime,
    ) -> Option<String> {
        let router_input = self.router_inputs.get(router_input_arn)?;
        let RouterInputConfiguration::DestinationEndpoint(projected) = &router_input.configuration
        else {
            return None;
        };
        if projected.endpoint_lifecycle_management != ENDPOINT_LIFECYCLE_MANAGED {
            return None;
        }
        let name = router_input.name.clone();
        let region_name = router_input.region_name.clone();
        let suffix = self.next_suffix();
        let id = router_resource_id(suffix);
        let arn = ::engine::emulator_arn(
            SERVICE_NAMESPACE,
            region,
            &destination_endpoint_resource_fragment(&id),
        );
        self.destination_endpoints.insert(
            arn.clone(),
            StoredDestinationEndpoint {
                arn: arn.clone(),
                id,
                name,
                description: String::new(),
                region_name,
                configuration: DestinationEndpointConfiguration::RouterInput(
                    RouterInputDestinationEndpointConfiguration {
                        router_input_arn: router_input_arn.to_string(),
                    },
                ),
                tags: BTreeMap::new(),
                client_token: None,
                created_at: now,
                updated_at: now,
                registration_state: ENDPOINT_REGISTRATION_STATE_REGISTERING.to_string(),
                pending_registration: Some(PendingStatus {
                    status: ENDPOINT_REGISTRATION_STATE_REGISTERED.to_string(),
                    due_at: now + TRANSITION_SPAN,
                }),
                connection_state: ENDPOINT_CONNECTION_STATE_DISCONNECTED.to_string(),
                pending_connection: None,
                connected_source: None,
                removal_due_at: None,
            },
        );
        Some(arn)
    }

    /// Register the source endpoint MediaConnect MANAGES for the router output
    /// `router_output_arn`. The router output side of
    /// [`Self::register_managed_destination_endpoint`], which documents the rule both follow.
    pub fn register_managed_source_endpoint(
        &mut self,
        router_output_arn: &str,
        region: &str,
        now: SystemTime,
    ) -> Option<String> {
        let router_output = self.router_outputs.get(router_output_arn)?;
        let RouterOutputConfiguration::SourceEndpoint(projected) = &router_output.configuration
        else {
            return None;
        };
        if projected.endpoint_lifecycle_management != ENDPOINT_LIFECYCLE_MANAGED {
            return None;
        }
        let name = router_output.name.clone();
        let region_name = router_output.region_name.clone();
        let suffix = self.next_suffix();
        let id = router_resource_id(suffix);
        let arn = ::engine::emulator_arn(
            SERVICE_NAMESPACE,
            region,
            &source_endpoint_resource_fragment(&id),
        );
        self.source_endpoints.insert(
            arn.clone(),
            StoredSourceEndpoint {
                arn: arn.clone(),
                id,
                name,
                description: String::new(),
                region_name,
                configuration: SourceEndpointConfiguration::RouterOutput(
                    RouterOutputSourceEndpointConfiguration {
                        router_output_arn: router_output_arn.to_string(),
                    },
                ),
                tags: BTreeMap::new(),
                client_token: None,
                created_at: now,
                updated_at: now,
                registration_state: ENDPOINT_REGISTRATION_STATE_REGISTERING.to_string(),
                pending_registration: Some(PendingStatus {
                    status: ENDPOINT_REGISTRATION_STATE_REGISTERED.to_string(),
                    due_at: now + TRANSITION_SPAN,
                }),
                connection_state: ENDPOINT_CONNECTION_STATE_DISCONNECTED.to_string(),
                pending_connection: None,
                connected_destinations: BTreeSet::new(),
                removal_due_at: None,
            },
        );
        Some(arn)
    }

    /// Settle every endpoint whose change the clock already made due, materialise the removal
    /// of every endpoint whose deregistration has come due, and drop every connection and
    /// every projection whose other side this store no longer holds.
    ///
    /// Called from [`Self::settle_due_transitions`], after the router resources are settled, so
    /// an endpoint that projects a router resource the clock has just taken away goes with it:
    /// it projects nothing, and every member it reports about that resource is read from the
    /// record ([`Self::source_endpoint_projection`]). Each of these was owed at the same instant
    /// as the removal that caused it, whether or not anybody called — the same rule under which
    /// a route into a removed router input is dropped there.
    pub(super) fn settle_due_endpoint_transitions(&mut self, now: SystemTime) {
        for endpoint in self.source_endpoints.values_mut() {
            endpoint.settle(now);
        }
        for endpoint in self.destination_endpoints.values_mut() {
            endpoint.settle(now);
        }
        self.source_endpoints
            .retain(|_, endpoint| !endpoint.is_removal_due(now));
        self.destination_endpoints
            .retain(|_, endpoint| !endpoint.is_removal_due(now));

        let router_outputs = &self.router_outputs;
        self.source_endpoints.retain(|_, endpoint| {
            source_endpoint_router_output_arn(&endpoint.configuration)
                .is_none_or(|arn| router_outputs.contains_key(arn))
        });
        let router_inputs = &self.router_inputs;
        self.destination_endpoints.retain(|_, endpoint| {
            destination_endpoint_router_input_arn(&endpoint.configuration)
                .is_none_or(|arn| router_inputs.contains_key(arn))
        });

        // A connection names an endpoint this store HOLDS on both sides: once one side is gone
        // the other is connected to nothing, so the association goes with it and that endpoint
        // is settled in the state the associations it has left put it in.
        let destinations: BTreeSet<String> = self.destination_endpoints.keys().cloned().collect();
        for endpoint in self.source_endpoints.values_mut() {
            let before = endpoint.connected_destinations.len();
            endpoint
                .connected_destinations
                .retain(|arn| destinations.contains(arn));
            if endpoint.connected_destinations.len() != before {
                endpoint.connection_state = endpoint.settled_connection_state().to_string();
            }
        }
        let sources: BTreeSet<String> = self.source_endpoints.keys().cloned().collect();
        for endpoint in self.destination_endpoints.values_mut() {
            if endpoint
                .connected_source
                .as_ref()
                .is_some_and(|arn| !sources.contains(arn))
            {
                endpoint.connected_source = None;
                endpoint.connection_state = endpoint.settled_connection_state().to_string();
            }
        }
    }
}
