// SPDX-License-Identifier: CC0-1.0

//! NOT COMPILED, and holds nothing: no module declares this file, and `types/mod.rs`
//! does not either.
//!
//! It was added by an earlier round of a fix to carry the two members every rendering of
//! a Direct Connect gateway reports — `directConnectGatewayArn` and
//! `directConnectGatewayType` — which the published model snapshot this crate ships
//! declares neither of. Both are declared instead where every other shape of this service
//! is, on the one `DirectConnectGateway` structure in `super::shared_types`, which names
//! the crate's own overlay model (`smithy-model/local-additions.json`) so the member list,
//! the schema and the serializer are generated rather than hand-written; see
//! `smithy-model/LOCAL-ADDITIONS.md`. Both are filled by the ONE projection of a stored
//! gateway (`crate::state::ComAmazonawsDirectconnectOvertureserviceState::gateway_output`),
//! so nothing is left for this file to hold.
//!
//! The file itself could not be removed from the fixer's checkout, which has no delete.
