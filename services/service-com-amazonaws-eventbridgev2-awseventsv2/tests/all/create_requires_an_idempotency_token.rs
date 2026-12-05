// SPDX-License-Identifier: CC0-1.0

//! Moved: what this service's creates do with `ClientToken` is pinned by
//! `crate::an_idempotency_token_is_required`, which is where the rule lives, beside
//! `crate::idempotency_token_value_boundary` for the values that member may carry.
//!
//! A call that takes the member is idempotent ON it and requires a usable value in it: a
//! request that states none — the member omitted, or stated with nothing in it — is the
//! MISSING parameter the recorded wire refuses, answered before the resource the request goes
//! on to name. A value that does carry characters is held to the member's own constraints
//! instead. The suite that pins both readings spans every call that takes the token: the three
//! creates and the rotation of a webhook credential.
