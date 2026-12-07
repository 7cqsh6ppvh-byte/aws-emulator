// SPDX-License-Identifier: CC0-1.0

//! Moved: what this service's creates do with `ClientToken` is pinned by
//! `crate::an_idempotency_token_is_required`, which is where the rule lives, beside
//! `crate::idempotency_token_value_boundary` for the values that member may carry and
//! `crate::a_create_states_its_client_token_or_writes_nothing` for what a create refused for it
//! leaves behind.
//!
//! A call that takes the member is idempotent ON it and REQUIRES a usable value in it: a
//! request that states none — the member omitted, or stated with a value of zero length — is
//! the MISSING parameter the recorded wire refuses, answered before the resource the request
//! goes on to name. A value that does carry characters is held to the member's own constraints
//! instead. The suite that pins both readings spans every call that takes the token: the three
//! creates and the rotation of a webhook credential.
