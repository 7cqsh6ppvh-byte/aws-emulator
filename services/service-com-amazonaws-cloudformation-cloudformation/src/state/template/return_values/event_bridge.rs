// SPDX-License-Identifier: CC0-1.0

//! The Amazon EventBridge entries of the return-value catalogue: the resource types this
//! emulator provisions in EventBridge, and the values their `Ref` and `Fn::GetAtt` resolve
//! to. One file of [`super`]'s per-type catalogue, re-exported from it so every caller keeps
//! one path for these names.

use super::*;

/// An Amazon EventBridge rule's resource type (the EventBridge model:
/// `cloudFormationName: Events`). This is a type `super::provisioning` creates in
/// EventBridge itself, and "Ref returns the rule name", so the rule a stack's output names
/// is the one `events DescribeRule` answers with.
pub const EVENTS_RULE: &str = "AWS::Events::Rule";

/// An Amazon EventBridge Pipes pipe's resource type (the Pipes model:
/// `cloudFormationName: Pipes`, `arnNamespace: pipes`). This is a type
/// `super::provisioning` creates in EventBridge Pipes itself, and "Ref returns the pipe
/// name" — which is the physical id the naming rules already compute for the type — so the
/// pipe a stack's output names is the one `pipes DescribePipe` answers with, and the `Arn`
/// and `CurrentState` the type publishes are the ones that service reports for it.
pub const PIPES_PIPE: &str = "AWS::Pipes::Pipe";

/// An Amazon EventBridge EVENT BUS's resource type (the EventBridge model:
/// `cloudFormationName: Events`). This is a type `super::provisioning` creates in
/// EventBridge itself, and "Ref returns the event bus name" — the `Name` property, which is
/// the identifier every EventBridge call on a bus takes and so the physical id the naming
/// rules compute for the type — so the bus another resource of the same stack names is the
/// one `events DescribeEventBus` answers with.
pub const EVENTS_EVENT_BUS: &str = "AWS::Events::EventBus";

/// A statement on an event bus's resource policy, as `AWS::Events::EventBusPolicy` declares
/// one. The resource is the GRANT, not a bus: `PutPermission` installs it on the bus the
/// declaration names and `RemovePermission` revokes it, and the type publishes no
/// `Fn::GetAtt` value of its own.
pub const EVENTS_EVENT_BUS_POLICY: &str = "AWS::Events::EventBusPolicy";

/// What `Fn::GetAtt` reads off an `AWS::Events::EventBus`, in the order
/// [`event_bus_attributes`] inserts them.
///
/// The type's documented return values are `Arn`, `Name` and `Policy`. The first two are
/// decided by the declaration — the bus's name is CloudFormation's to decide and its ARN is
/// built from that name — while `Policy` is the document the bus HOLDS, which no declaration
/// states and a newly created bus has none of: it is read off EventBridge's own answer where
/// something has installed one ([`crate::state::provisioner::event_buses`]) rather than
/// computed from the template.
pub(super) const EVENTS_EVENT_BUS_ATTRIBUTES: &[&str] = &["Arn", "Name"];

/// The attributes an `AWS::Events::EventBus` named `name` publishes
/// ([`EVENTS_EVENT_BUS_ATTRIBUTES`]): its `Name`, which is the name the bus is created
/// under, and the ARN EventBridge mints for a bus of that name in `region` — the same ARN
/// that service's own `event_bus_arn` builds, since both are the one account id this
/// emulator mints plus the bus's name.
pub(super) fn event_bus_attributes(region: &str, name: &str) -> BTreeMap<String, String> {
    let mut attributes = BTreeMap::new();
    attributes.insert("Arn".to_string(), event_bus_arn(region, name));
    attributes.insert("Name".to_string(), name.to_string());
    attributes
}

/// The ARN of the event bus `name` in `region`:
/// `arn:aws:events:<region>:<account>:event-bus/<name>`.
pub fn event_bus_arn(region: &str, name: &str) -> String {
    ::emulator_server::emulator_arn(EVENTS_ARN_NAMESPACE, region, &format!("event-bus/{name}"))
}

/// The ARN namespace Amazon EventBridge mints its resources under: that model's
/// `awsService.arnNamespace`, which is `events`.
pub(super) const EVENTS_ARN_NAMESPACE: &str = "events";

/// An Amazon EventBridge CONNECTION's resource type: the authorization an api destination
/// invokes its endpoint with, which `CreateConnection` makes under the name the template
/// states. This is a type `super::provisioning` creates in EventBridge itself, and "Ref
/// returns the connection name" — the `Name` property, which is the identifier every
/// EventBridge call on a connection takes — so the connection a stack's output names is the
/// one `events DescribeConnection` answers with.
pub const EVENTS_CONNECTION: &str = "AWS::Events::Connection";

/// An Amazon EventBridge API DESTINATION's resource type: the HTTP invocation endpoint a rule
/// target can address, which `CreateApiDestination` makes under the name the template states
/// and binds to the connection its `ConnectionArn` names. `Ref` returns that name, which is
/// what `events DescribeApiDestination` resolves.
pub const EVENTS_API_DESTINATION: &str = "AWS::Events::ApiDestination";

/// An Amazon EventBridge ARCHIVE's resource type: the record of the events one bus routes,
/// which `CreateArchive` makes under the name the template states. `Ref` returns the archive
/// name — the `ArchiveName` property, which is the identifier every EventBridge call on an
/// archive takes.
pub const EVENTS_ARCHIVE: &str = "AWS::Events::Archive";

/// An Amazon EventBridge GLOBAL ENDPOINT's resource type: the pair of event buses a client
/// publishes to through ONE address, which `CreateEndpoint` makes under the name the template
/// states. `Ref` returns that name, which is what `events DescribeEndpoint` resolves.
pub const EVENTS_ENDPOINT: &str = "AWS::Events::Endpoint";

/// What `Fn::GetAtt` reads off an `AWS::Events::Connection`, in the order
/// [`connection_attributes`] inserts them.
///
/// Both are values only EventBridge can produce: a connection's ARN carries the identifier
/// that service mints beneath the connection's name
/// (`^arn:…:connection\/[\.\-_A-Za-z0-9]+\/[\-A-Za-z0-9]+$`), and `SecretArn` is "the ARN of
/// the secret created from the authorization parameters" — a secret of AWS Secrets Manager
/// that exists only once the connection has been created. So each resolves to the stand-in
/// these naming rules compute ([`service_assigned_document`]) until the provider has reported
/// what that service really answered.
pub(super) const EVENTS_CONNECTION_ATTRIBUTES: &[&str] = &["Arn", "SecretArn"];

/// The attributes an `AWS::Events::Connection` named `name` publishes
/// ([`EVENTS_CONNECTION_ATTRIBUTES`]), each a stand-in for the reason that list records.
pub(super) fn connection_attributes(name: &str) -> BTreeMap<String, String> {
    stood_in_for(name, EVENTS_CONNECTION_ATTRIBUTES)
}

/// What `Fn::GetAtt` reads off an `AWS::Events::ApiDestination`: its `Arn`, which carries the
/// identifier EventBridge mints beneath the destination's name
/// (`^arn:…:api-destination\/[\.\-_A-Za-z0-9]+\/[\-A-Za-z0-9]+$`) and so is that service's to
/// produce — the position a connection's own ARN above is in.
pub(super) const EVENTS_API_DESTINATION_ATTRIBUTES: &[&str] = &["Arn"];

/// The attributes an `AWS::Events::ApiDestination` named `name` publishes
/// ([`EVENTS_API_DESTINATION_ATTRIBUTES`]), each a stand-in until the provider has reported
/// what EventBridge answered — read off the published list, so the two cannot drift apart.
pub(super) fn api_destination_attributes(name: &str) -> BTreeMap<String, String> {
    stood_in_for(name, EVENTS_API_DESTINATION_ATTRIBUTES)
}

/// The attributes `attributes` names, each resolving to the stand-in these naming rules compute
/// for a value only the owning service can produce ([`service_assigned_document`]).
fn stood_in_for(name: &str, attributes: &[&str]) -> BTreeMap<String, String> {
    attributes
        .iter()
        .map(|attribute| {
            (
                (*attribute).to_string(),
                service_assigned_document(name, attribute),
            )
        })
        .collect()
}

/// What `Fn::GetAtt` reads off an `AWS::Events::Archive`: its `Arn`, which EventBridge builds
/// from the Region and the archive's own name — the same ARN that service's own `archive_arn`
/// builds, so it is computed here rather than stood in for.
pub(super) const EVENTS_ARCHIVE_ATTRIBUTES: &[&str] = &["Arn"];

/// The attributes an `AWS::Events::Archive` named `name` publishes
/// ([`EVENTS_ARCHIVE_ATTRIBUTES`]): the one ARN that list names, which is computed rather than
/// stood in for.
pub(super) fn archive_attributes(region: &str, name: &str) -> BTreeMap<String, String> {
    let mut attributes = BTreeMap::new();
    attributes.insert("Arn".to_string(), archive_arn(region, name));
    attributes
}

/// The ARN of the archive `name` in `region`: `arn:aws:events:<region>:<account>:archive/<name>`.
pub fn archive_arn(region: &str, name: &str) -> String {
    ::emulator_server::emulator_arn(EVENTS_ARN_NAMESPACE, region, &format!("archive/{name}"))
}

/// What `Fn::GetAtt` reads off an `AWS::Events::Endpoint`, in the order
/// [`endpoint_attributes`] inserts them.
///
/// The `Arn` is built from the Region and the endpoint's own name, so it is computed; the
/// other three are EventBridge's own to produce — `EndpointId` is the subdomain that service
/// mints for the endpoint, `EndpointUrl` is the address it publishes it at, and `State` is the
/// state it reports the endpoint in — so each stands in until the provider has reported what
/// that service answered.
pub(super) const EVENTS_ENDPOINT_ATTRIBUTES: &[&str] =
    &["Arn", "EndpointId", "EndpointUrl", "State"];

/// The attributes an `AWS::Events::Endpoint` named `name` publishes
/// ([`EVENTS_ENDPOINT_ATTRIBUTES`]), read off that published list so the two cannot drift
/// apart: each stands in, less the ARN, which these naming rules compute.
pub(super) fn endpoint_attributes(region: &str, name: &str) -> BTreeMap<String, String> {
    let mut attributes = stood_in_for(name, EVENTS_ENDPOINT_ATTRIBUTES);
    attributes.insert("Arn".to_string(), endpoint_arn(region, name));
    attributes
}

/// The ARN of the global endpoint `name` in `region`:
/// `arn:aws:events:<region>:<account>:endpoint/<name>`.
pub fn endpoint_arn(region: &str, name: &str) -> String {
    ::emulator_server::emulator_arn(EVENTS_ARN_NAMESPACE, region, &format!("endpoint/{name}"))
}

/// The event bus a rule declaring none is bound to — "if you omit this, the default event
/// bus is used" (`PutRule$EventBusName`, `PutPermission$EventBusName`) — and the one bus
/// whose name a rule ARN does not carry a segment for.
pub const DEFAULT_EVENT_BUS: &str = "default";

/// The bus NAME an `EventBusName` property names.
///
/// EventBridge's `EventBusNameOrArn` admits either a bare name or an event-bus ARN, so an
/// ARN is reduced to everything after its `event-bus/` resource-type segment — the whole
/// remainder, not the text after the last `/`, because a bus name may itself carry `/`.
pub fn event_bus_name(declared: &str) -> String {
    match declared.split_once(":event-bus/") {
        Some((_, name)) => name.to_string(),
        None => declared.to_string(),
    }
}
