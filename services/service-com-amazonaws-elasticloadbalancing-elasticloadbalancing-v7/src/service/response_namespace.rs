// SPDX-License-Identifier: CC0-1.0

//! WHERE this front door's responses declare its XML namespace: on the response element,
//! once.
//!
//! The rule is the PROTOCOL's and belongs to no one service — every Query response is one
//! document in the one namespace its model declares, and AWS declares it as the default
//! namespace of the response element alone — so it lives in the crate the services share
//! ([`service_common::query_response_namespace`]), and this module is only where THIS
//! service joins it: the namespace its own envelope carries, and the protocol
//! `Service::override_protocol` hands back.
//!
//! What follows for this service: a response whose first serialized element is a STRUCTURE —
//! an element of `PolicyDescriptions`, of `LoadBalancerDescriptions`, of any list of
//! structures this API answers with — no longer carries a second declaration of that
//! namespace on that one element, which AWS never sends and which described the first
//! element of such a list differently from every other.
//!
//! Nothing else about the wire changes: routing, every reading of a request, the response
//! envelope and the error envelope stay the framework's.

use service_common::query_response_namespace::QueryOneNamespaceDeclaration;

/// This service's XML namespace, as the model declares it
/// (`smithy_query(query="service_info")` reports `xmlNamespace.uri`).
///
/// Stated here because the protocol below is CONSTRUCTED rather than taken from the generated
/// entry, and the namespace is part of the envelope that entry builds its own protocol with:
/// the replacement has to be the SAME protocol, differing only in where that namespace is
/// declared.
pub const XML_NAMESPACE: &str = "http://elasticloadbalancing.amazonaws.com/doc/2012-06-01/";

/// The protocol this front door serves: the framework's `awsQuery`, answering with the
/// namespace declared where AWS declares it.
pub fn protocol() -> QueryOneNamespaceDeclaration<::aws_smithy_schema_server::QueryServerProtocol> {
    QueryOneNamespaceDeclaration::aws_query(XML_NAMESPACE)
}
