// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-signerdata-signerdataplane service: there is
//! none, and this module says why.
//!
//! The service models exactly one operation, the `@readonly` `GetRevocationStatus`
//! read, and what that read reports is the revocations AWS Signer RECORDED: a
//! revocation enters this emulator only through the Signer CONTROL plane
//! (`RevokeSigningProfile` writes one on a signing profile, `RevokeSignature` one on a
//! signing job's signature), which keeps them on the profile and job records in its own
//! store. That store is the one source of those facts, and this endpoint reports it —
//! see [`crate::ops::get_revocation_status`], which answers through the same reading of
//! those records the control plane's endpoint answers this route with, so the two
//! endpoints of one route cannot come to report different revocations for one signature.
//!
//! This endpoint therefore keeps NO registry of its own. One here would be a second
//! copy of a fact this emulator already holds, and nothing on the data plane could ever
//! write it — the model declares no write operation at all — so a read of it could only
//! ever answer that nothing is revoked, which on a revocation check is a fail-open
//! answer. The state type below exists because the generated crate root publishes one
//! per service; it holds nothing, and no handler reaches for it.
//!
//! Which requests reach that read is [`crate::service`]'s subject: the control plane
//! holds the profiles and signing jobs its own revoke operations write, so it serves
//! `/revocations` for the shared `signer` signing name — every request an SDK signs,
//! whichever endpoint host it sends it to — and this service answers the requests
//! addressed at its OWN endpoint key.

/// Per-service state for com-amazonaws-signerdata-signerdataplane: empty, because this
/// endpoint holds no resource and no record of its own (see the module docs). The
/// records its one operation reports live in the Signer control plane's store, which
/// that operation reads through the control plane's own `mounted_service_state` — the
/// accessor that answers whether that service is mounted on this engine at all, since
/// the records of a service nobody mounted are absent rather than empty.
#[derive(Debug, Default)]
pub struct ComAmazonawsSignerdataSignerdataplaneState;

/// The message for the one failure that is not about the request: the store holding
/// Signer's revocation records — the control plane's, the only writer of one — is not
/// mounted on this engine, so there is nothing to report a revocation status from.
pub const NO_REVOCATION_RECORDS: &str =
    "the AWS Signer revocation records are not mounted on this engine";
