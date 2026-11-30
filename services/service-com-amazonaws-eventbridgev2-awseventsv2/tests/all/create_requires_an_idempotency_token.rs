// SPDX-License-Identifier: CC0-1.0

//! Moved: what this service's creates do with `ClientToken` is pinned by
//! `crate::an_idempotency_token_is_required`, which is where the rule lives.
//!
//! The member is `@idempotencyToken` and not `@required`
//! (`smithy_query(query="shape", shape="ClientToken")`), so a code-generated client fills it
//! in and a request that OMITS it is a legal non-idempotent call, served with no token for a
//! later retry to replay. What the recorded wire refuses is the request that STATES the
//! member with no value in it — the MISSING parameter it is, answered before the resource the
//! request goes on to name. The suite that pins both halves spans every call that takes the
//! token: the three creates and the rotation of a webhook credential.
