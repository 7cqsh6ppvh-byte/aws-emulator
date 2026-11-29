// SPDX-License-Identifier: CC0-1.0

//! Moved: the rule this suite used to pin — that every create of this service refuses a
//! request stating no `ClientToken` — is this service's after all, and
//! `crate::an_idempotency_token_is_required` is where it lives.
//!
//! The member is `@idempotencyToken` and not `@required`
//! (`smithy_query(query="shape", shape="ClientToken")`), so a code-generated client fills it
//! in; the recorded wire shows the service requiring a value in it all the same, and
//! refusing a request that states none for the MISSING parameter it is rather than for the
//! resource the request goes on to name. The suite that pins it spans every call that takes
//! the token — the three creates and the rotation of a webhook credential — each way a
//! request states no value in the member, and the complement that states one.
