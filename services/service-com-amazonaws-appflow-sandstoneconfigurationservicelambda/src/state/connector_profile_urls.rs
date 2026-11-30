// SPDX-License-Identifier: CC0-1.0

//! The URL properties of a connector profile's configuration, and the one reading of WHICH of
//! them AppFlow accepts.
//!
//! A connector profile's connector-specific properties carry the ADDRESS of the application
//! instance the profile is for — "the location of the ServiceNow resource", "the location of the
//! SAPOData resource", the token and authorization-code endpoints an OAuth flow is run against,
//! "the JDBC URL of the Amazon Redshift cluster" (`smithy_query(query="shape",
//! shape="ServiceNowConnectorProfileProperties")` and the sibling property shapes). AppFlow
//! reaches that address itself while it defines the profile, so a value that could not address an
//! application at all is a defect in the REQUEST: it is refused with the modelled
//! `ValidationException` (@httpError 400, "The request has invalid or missing parameters") before
//! anything is stored, rather than accepted and left to fail every flow.
//!
//! The model's own constraints on those members (`InstanceUrl`: @length 0..256 and `^\S+$`;
//! `ApplicationHostUrl`, `TokenUrl` and `AuthCodeUrl`: the http(s) URL character class;
//! `DatabaseUrl`: @length 0..512 and `^\S+$`) are enforced by the request walk ahead of this and
//! are not restated here. What this adds is the one thing those constraints cannot state: the
//! value has to name a HOST that could be an application instance. Three kinds of value cannot,
//! and each of them is decided here without asking anything of the network — this emulator opens
//! no connection:
//!
//! * a value carrying NO host at all, which addresses nothing;
//! * a host the public namespace establishes does not exist — a name under one of the top-level
//!   domains the root zone never delegates
//!   ([`::service_common::vpc_private_dns::established_not_to_exist`]);
//! * a host that names only the LOOPBACK interface of the machine resolving it
//!   ([`::service_common::data_plane_addressing::names_the_loopback_interface`]), which is never
//!   an application AppFlow could reach from its own side.
//!
//! The reading is the connector profile's, not one connector's: every URL property of every
//! connector type the configuration can carry is judged the same way, and the member the refusal
//! names is the one whose value failed. The two operations that STORE a configuration
//! (`CreateConnectorProfile`, `UpdateConnectorProfile`) both ask here, so one cannot accept a
//! configuration the other would refuse.
//!
//! Two members are deliberately NOT judged: `CustomConnector$profileProperties` is a free-form
//! map whose keys and values are the registered connector's own, so nothing here knows which of
//! them is an address; and `Snowflake$privateLinkServiceName` is a VPC endpoint service name
//! rather than a URL, with its own modelled pattern.

use crate::ops::types::ConnectorProfileProperties;

/// The member of a connector's properties that carries the address of the application instance,
/// as the wire spells it (`instanceUrl`) — the name the refusal reports. One name for every
/// connector type that declares it, because it is one member of one configuration either way.
const INSTANCE_URL: &str = "instanceUrl";

/// The member carrying the JDBC URL of an Amazon Redshift cluster, as the wire spells it.
const DATABASE_URL: &str = "databaseUrl";

/// The member carrying the location of a SAPOData resource, as the wire spells it.
const APPLICATION_HOST_URL: &str = "applicationHostUrl";

/// The member carrying the endpoint OAuth tokens are fetched from, as the wire spells it; see
/// [`INSTANCE_URL`] on the two shapes that declare it (`OAuthProperties`, `OAuth2Properties`).
const TOKEN_URL: &str = "tokenUrl";

/// The member carrying the endpoint an OAuth authorization code is fetched from, as the wire
/// spells it.
const AUTH_CODE_URL: &str = "authCodeUrl";

/// Why the configuration's URL properties are ones AppFlow would not accept, as the message of
/// the `ValidationException` the request is refused with — or `None` when every URL the
/// configuration states names a host that could be an application instance.
///
/// The FIRST property that fails decides the refusal, in the order the configuration declares the
/// connectors: one request carries one connector's properties, so at most one connector's members
/// are ever examined, and the order is fixed rather than dependent on the request.
///
/// Shared by `CreateConnectorProfile` and `UpdateConnectorProfile`, and asked BEFORE either of
/// them writes anything or reaches another service, so a refused configuration leaves no profile,
/// no credentials secret and no trace of itself behind.
#[must_use]
pub fn unacceptable_connector_profile_url(
    properties: &ConnectorProfileProperties,
) -> Option<String> {
    stated_urls(properties)
        .into_iter()
        .find(|(_member, value)| !names_an_application_host(value))
        .map(|(member, value)| super::invalid_input_for_member(value, member))
}

/// Every URL property the configuration STATES, each with the member name it is stated under, in
/// the order `ConnectorProfileProperties` declares the connectors.
///
/// A member left out, and one stated empty, state no address: an optional URL the request does
/// not carry is nothing to judge, exactly as a profile that names no Data API role is nothing to
/// put to IAM ([`super::unusable_connector_profile_role`]).
fn stated_urls(properties: &ConnectorProfileProperties) -> Vec<(&'static str, &str)> {
    let mut stated: Vec<(&'static str, &str)> = Vec::new();
    if let Some(datadog) = properties.datadog.as_ref() {
        stated.push((INSTANCE_URL, &datadog.instance_url));
    }
    if let Some(dynatrace) = properties.dynatrace.as_ref() {
        stated.push((INSTANCE_URL, &dynatrace.instance_url));
    }
    if let Some(infor_nexus) = properties.infor_nexus.as_ref() {
        stated.push((INSTANCE_URL, &infor_nexus.instance_url));
    }
    if let Some(marketo) = properties.marketo.as_ref() {
        stated.push((INSTANCE_URL, &marketo.instance_url));
    }
    if let Some(database_url) = properties
        .redshift
        .as_ref()
        .and_then(|redshift| redshift.database_url.as_deref())
    {
        stated.push((DATABASE_URL, database_url));
    }
    if let Some(instance_url) = properties
        .salesforce
        .as_ref()
        .and_then(|salesforce| salesforce.instance_url.as_deref())
    {
        stated.push((INSTANCE_URL, instance_url));
    }
    if let Some(service_now) = properties.service_now.as_ref() {
        stated.push((INSTANCE_URL, &service_now.instance_url));
    }
    if let Some(slack) = properties.slack.as_ref() {
        stated.push((INSTANCE_URL, &slack.instance_url));
    }
    if let Some(veeva) = properties.veeva.as_ref() {
        stated.push((INSTANCE_URL, &veeva.instance_url));
    }
    if let Some(zendesk) = properties.zendesk.as_ref() {
        stated.push((INSTANCE_URL, &zendesk.instance_url));
    }
    if let Some(sapo_data) = properties.sapo_data.as_ref() {
        stated.push((APPLICATION_HOST_URL, &sapo_data.application_host_url));
        if let Some(o_auth) = sapo_data.o_auth_properties.as_ref() {
            stated.push((TOKEN_URL, &o_auth.token_url));
            stated.push((AUTH_CODE_URL, &o_auth.auth_code_url));
        }
    }
    if let Some(o_auth2) = properties
        .custom_connector
        .as_ref()
        .and_then(|custom_connector| custom_connector.o_auth2_properties.as_ref())
    {
        stated.push((TOKEN_URL, &o_auth2.token_url));
    }
    if let Some(instance_url) = properties
        .pardot
        .as_ref()
        .and_then(|pardot| pardot.instance_url.as_deref())
    {
        stated.push((INSTANCE_URL, instance_url));
    }
    stated.retain(|(_member, value)| !value.trim().is_empty());
    stated
}

/// Whether `value` names a host that could be the application instance a profile is for: it
/// carries a host, the public namespace does not establish that the host is absent, and the host
/// is not the resolving machine's own loopback interface.
fn names_an_application_host(value: &str) -> bool {
    let host = stated_host(value);
    !host.is_empty()
        && !::service_common::vpc_private_dns::established_not_to_exist(host)
        && !::service_common::data_plane_addressing::names_the_loopback_interface(host)
}

/// The HOST `value` names: the authority after its scheme — which is where a JDBC URL carries one
/// too (`jdbc:redshift://<host>:<port>/<database>`) — with the path, the query, any userinfo and
/// the port taken off, and the trailing dot of a fully qualified name removed.
///
/// Empty for a value that names no host at all, which is a value that addresses nothing.
fn stated_host(value: &str) -> &str {
    let authority = ::service_common::data_plane_addressing::url_authority(value.trim());
    let authority = authority.split(['/', '?', '#']).next().unwrap_or(authority);
    ::service_common::data_plane_addressing::host_only(authority).trim_end_matches('.')
}
