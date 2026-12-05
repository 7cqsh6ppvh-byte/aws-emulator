// SPDX-License-Identifier: CC0-1.0

//! Every rule an integration's stored configuration has to satisfy, and the sentence each
//! refusal carries.
//!
//! Which members name what the integration invokes, the payload format its type supports,
//! the connection a private integration connects through and the variables its selection
//! expression may name: one statement of each, shared by both writers of an integration
//! (`CreateIntegration` and `UpdateIntegration`), so the create and the patch cannot
//! disagree about any of them. [`super`] re-exports every public item here, so a handler
//! reaches each name as `crate::state::…`.

use super::*;

/// `Ok(())`, or why this integration's payload format version cannot be stored — the
/// message for the operation's `BadRequestException`.
///
/// One rule, straight from `Integration$PayloadFormatVersion`: "Supported values for
/// Lambda proxy integrations are 1.0 and 2.0. For all other integrations, 1.0 is the
/// only supported value." A Lambda proxy integration is the `AWS_PROXY` type invoking a
/// function, so an `AWS_PROXY` integration that names an AWS service action through an
/// `IntegrationSubtype` instead is one of the "all other integrations".
///
/// The refusal is worded for what the request got wrong. An integration naming an
/// `IntegrationSubtype` names the OPERATION to invoke, and no such operation has any
/// behaviour for a payload other than 1.0, so API Gateway refuses the operation rather than
/// the version ([`integration_subtype::unsupported_subtype_operation_message`]); for every
/// other integration the version member itself is what is unsupported, and the sentence
/// names it together with the `IntegrationType` that does not support it.
pub fn validate_payload_format_version(
    integration_type: &str,
    integration_subtype: Option<&str>,
    payload_format_version: Option<&str>,
) -> Result<(), String> {
    let Some(version) = payload_format_version else {
        return Ok(());
    };
    let supported = if is_lambda_proxy_integration(integration_type, integration_subtype) {
        LAMBDA_PROXY_PAYLOAD_FORMAT_VERSIONS
    } else {
        &[ONLY_PAYLOAD_FORMAT_VERSION]
    };
    if !supported.contains(&version) {
        if let Some(subtype) = service_action_subtype(integration_type, integration_subtype) {
            return Err(integration_subtype::unsupported_subtype_operation_message(
                subtype,
            ));
        }
        // API Gateway's own sentence for this refusal. The FIXED text is
        // "PayloadFormatVersion " … " is not supported for integration of type "; the two
        // variable parts are the value the request sent for the member and the
        // `IntegrationType` that makes it unsupported, so the sentence names both halves of
        // what was rejected.
        return Err(format!(
            "PayloadFormatVersion {version} is not supported for integration of type \
             {integration_type}"
        ));
    }
    Ok(())
}

/// The one `IntegrationType` that names no endpoint, from `INTEGRATION_TYPE_VALUES`:
/// "MOCK: for integrating the route or method request with API Gateway as a 'loopback'
/// endpoint without invoking any backend."
pub const MOCK_INTEGRATION_TYPE: &str = "MOCK";

/// The `ConnectionType` of a private integration, from `CONNECTION_TYPE_VALUES`: the
/// one that connects through a VPC link and so needs the link's id.
pub const VPC_LINK_CONNECTION_TYPE: &str = "VPC_LINK";

/// Every `IntegrationType` an api whose protocol is not WebSocket may be associated
/// with: the values of the modelled enum that [`WEBSOCKET_ONLY_INTEGRATION_TYPES`] does
/// not claim, in the enum's own order.
///
/// Those are exactly the two the member documents as proxy integrations — "also
/// referred to as a Lambda proxy integration" (`AWS_PROXY`) and "also referred to as the
/// HTTP proxy integration" (`HTTP_PROXY`) — which is what the refusal below calls them.
pub fn non_websocket_integration_types() -> Vec<&'static str> {
    wire::INTEGRATION_TYPE_VALUES
        .iter()
        .copied()
        .filter(|value| !WEBSOCKET_ONLY_INTEGRATION_TYPES.contains(value))
        .collect()
}

/// `Ok(())`, or why an api of this `ProtocolType` cannot be associated with an
/// integration of this `IntegrationType` — the message for the operation's
/// `BadRequestException`.
///
/// One rule: an api supports only the integration types its own protocol has behaviour
/// for, and the three the member's documentation marks "Supported only for WebSocket
/// APIs" ([`WEBSOCKET_ONLY_INTEGRATION_TYPES`]) are therefore not ones an api of any
/// other protocol may carry. The refusal names the types that api MAY be associated
/// with (see [`non_websocket_integration_types`]) rather than the value it refused, so
/// what the caller has to send instead is in the message.
///
/// Every writer of an integration routes through here — the create, the update and an
/// import — so the gate and its wording cannot differ between them.
pub fn validate_integration_type_for_protocol(
    protocol_type: &str,
    integration_type: &str,
) -> Result<(), String> {
    if protocol_type == WEBSOCKET_PROTOCOL_TYPE
        || !WEBSOCKET_ONLY_INTEGRATION_TYPES.contains(&integration_type)
    {
        return Ok(());
    }
    Err(format!(
        "Currently, an API with a protocol type of {protocol_type} may only be \
         associated with proxy integrations ({})",
        non_websocket_integration_types().join(", ")
    ))
}

/// `Ok(())`, or why this integration's configuration cannot hold together — the message
/// for the operation's `BadRequestException`.
///
/// The rules an integration RECORD has to satisfy, whatever wrote it, so a create and a
/// later update cannot disagree about them; an update checks the MERGED record, which is
/// the one the api would carry:
///
/// * an `IntegrationSubtype` names the AWS service action an AWS_PROXY integration
///   invokes ("Supported only for HTTP API AWS_PROXY integrations. Specifies the AWS
///   service action to invoke", `CreateIntegration$IntegrationSubtype` — the protocol
///   half of that clause is the protocol gate's, this is the type half);
/// * an `IntegrationUri` is needed only when the URI is what names what the integration
///   invokes: `MOCK` invokes nothing and a subtype names the action itself;
/// * the payload format version is the one the type supports (see
///   [`validate_payload_format_version`]);
/// * "The ID of the VPC link for a private integration" is what a `VPC_LINK` connection
///   connects through, and it means nothing without one; what such a connection DELIVERS to
///   is an endpoint of the account (see [`private_integration_uri`]);
/// * a template selection expression names only variables the service evaluates (see
///   [`validate_selection_expression`]).
pub fn validate_integration(
    integration_type: &str,
    integration_subtype: Option<&str>,
    integration_uri: Option<&str>,
    payload_format_version: Option<&str>,
    connection_type: &str,
    connection_id: Option<&str>,
    template_selection_expression: Option<&str>,
) -> Result<(), String> {
    if integration_subtype.is_some() && integration_type != AWS_PROXY_INTEGRATION_TYPE {
        return Err(format!(
            "IntegrationSubtype is supported only for integrations of type \
             {AWS_PROXY_INTEGRATION_TYPE}, and this integration's IntegrationType is \
             {integration_type}"
        ));
    }
    if integration_uri.is_none_or(str::is_empty)
        && integration_type != MOCK_INTEGRATION_TYPE
        && integration_subtype.is_none()
    {
        return Err(format!(
            "IntegrationUri is required for an integration of type {integration_type}."
        ));
    }
    if let Some(uri) = integration_uri.filter(|uri| !uri.is_empty()) {
        validate_integration_uri(integration_type, uri)?;
    }
    validate_payload_format_version(
        integration_type,
        integration_subtype,
        payload_format_version,
    )?;
    if connection_type == VPC_LINK_CONNECTION_TYPE && connection_id.is_none_or(str::is_empty) {
        return Err(format!(
            "ConnectionId must be set to vpcLinkId for ConnectionType {VPC_LINK_CONNECTION_TYPE}"
        ));
    }
    // ...and what such a connection DELIVERS to is an endpoint of the account rather than an
    // address: an ELB listener or an AWS Cloud Map service ([`private_integration_uri`]).
    private_integration_uri::validate_private_integration_uri(connection_type, integration_uri)?;
    if let Some(expression) = template_selection_expression {
        validate_selection_expression(expression)?;
    }
    Ok(())
}
