// SPDX-License-Identifier: CC0-1.0

//! The classes this endpoint names the failures of request authentication, which its model
//! declares no shape for.
//!
//! The emulator verifies every signature centrally and a service never checks one itself, so
//! what reaches this crate is ONE structural refusal — authentication refused the caller —
//! carrying the layer's own generic code (`AccessDenied`), which is an AUTHORIZATION denial:
//! the answer a KNOWN principal gets for an action its policies do not permit. AWS's SigV4
//! front door splits that refusal, and the split is what an SDK branches on — a caller that
//! presented NO credential is sent to credential DISCOVERY, one whose key resolves to nothing
//! to its credential chain, and one whose signature does not verify to the secret half of its
//! key pair.
//!
//! The rule and the sentences are the tree's ([`::service_common::authentication_refusal`],
//! whose module docs carry them). What belongs to this endpoint, and so what lives here, are
//! the CODES: this service's model declares no authentication error at all — every operation
//! lists only its own input and not-found errors
//! (`smithy_query(query="operation",operation="GetHostedZone")`), and
//! `smithy_query(query="shape",shape="MissingAuthenticationToken")` finds no such shape — so
//! the classes are the ones AWS's SigV4 front door answers for this endpoint, named
//! unqualified as an XML endpoint names them, rather than any shape the model publishes.
//!
//! Nothing here reads a credential, a secret or any state: one code is translated into
//! another, and the request is read only for WHICH SigV4 presentation it carries. The status
//! and the error envelope stay with the protocol that owns them, so the refusal is rendered in
//! this service's own `<ErrorResponse>` ([`super::envelope`]).

use ::service_common::authentication_refusal::StatedAuthenticationRefusal;

/// The class AWS answers a request that presented NO credential at all with — the one class
/// that says "you sent no credentials" — as this endpoint names it.
const MISSING_CREDENTIAL: &str = "MissingAuthenticationToken";

/// The class it answers an access key id that resolves to no credential, and a security token
/// that is not the one issued for the credential presenting it, with: an AUTHENTICATION
/// failure, since no principal was found, and so the code an SDK re-resolves its credential
/// chain on.
const UNRESOLVED_CREDENTIAL: &str = "InvalidClientTokenId";

/// The class it answers a credential that DOES resolve whose signature does not verify under
/// that credential's secret with: the caller is known, and the code points at the secret half
/// of the pair rather than at the key id.
const SIGNATURE_MISMATCH: &str = "SignatureDoesNotMatch";

/// This endpoint's vocabulary for the three failures of request authentication, handed to the
/// shared wrapper that restates the layer's verdict in it.
pub const STATED: StatedAuthenticationRefusal = StatedAuthenticationRefusal {
    unresolved_credential: UNRESOLVED_CREDENTIAL,
    signature_mismatch: SIGNATURE_MISMATCH,
    missing_credential: Some(MISSING_CREDENTIAL),
};
