// SPDX-License-Identifier: CC0-1.0

//! Retired: the reading this suite pinned — that a call OMITTING the idempotency-token member
//! is served as a non-idempotent call — is not what the recorded wire answers, so the rule and
//! every case of it now live in `crate::an_idempotency_token_is_required`.
//!
//! The model leaves `ClientToken` `@idempotencyToken` rather than `@required` and documents
//! that a code-generated client fills it in, which is what this suite read the member's
//! absence by. Recorded behaviour of this service's creates is the stronger evidence and says
//! otherwise: a create that states no value in the member is answered `400`
//! `InvalidInputException` with the whole `Message` `ClientToken is required` — the creates of
//! an event bus, of an EventSource and of a subscriber alike, and for the latter two even
//! where the request goes on to name an event bus that does not exist, which is what says the
//! parameter is decided before that bus is resolved. `crate::an_idempotency_token_is_required`
//! drives both ways of stating no value (the member omitted, and the member stated empty) over
//! every call that takes it, and `crate::idempotency_token_value_boundary` separates that
//! missing parameter from a value that is merely not valid.
