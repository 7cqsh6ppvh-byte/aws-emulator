// SPDX-License-Identifier: CC0-1.0

//! Moved: what this service's creates do with `ClientToken` is pinned by
//! `crate::an_idempotency_token_is_required`, which is where the rule lives.
//!
//! The member is `@idempotencyToken` and not `@required`
//! (`smithy_query(query="shape", shape="ClientToken")`), which is why a code-generated client
//! fills it in; a call that takes it is idempotent ON it, so a request that STATES the member
//! with no value in it is the MISSING parameter the recorded wire refuses, answered before the
//! resource the request goes on to name. A request that OMITS the member states no idempotency
//! at all and is served by every call that takes it
//! (`crate::a_call_omitting_the_idempotency_token_is_served`). The suite that pins both
//! readings spans every call that takes the token: the three creates and the rotation of a
//! webhook credential.
