// SPDX-License-Identifier: CC0-1.0

//! Retired. The schema-and-codec macros this module held existed only because
//! `#[smithy_macros::smithy(shape = ...)]` admits exactly the member list the on-disk model
//! declares, and three of this service's response shapes had to report a member the model of
//! the day did not declare: the key hashes a SAML provider's metadata publishes, and the
//! trusted-identity-propagation flag each provider listing entry carries.
//!
//! The current model declares all three — `GetSAMLProviderResponse$SAMLKeyHashes`,
//! `SAMLProviderListEntry$IsTrustedIdentityPropagationEnabled` and
//! `OpenIDConnectProviderListEntry$IsTrustedIdentityPropagationEnabled`
//! (`smithy_query(query="shape", shape="GetSAMLProviderResponse,SAMLProviderListEntry,
//! OpenIDConnectProviderListEntry")`) — so the derive renders each of those structures from
//! the model again and nothing needs the macros. `types/mod.rs` no longer declares this
//! module, and the file is left empty of code rather than carrying machinery no shape reaches.
