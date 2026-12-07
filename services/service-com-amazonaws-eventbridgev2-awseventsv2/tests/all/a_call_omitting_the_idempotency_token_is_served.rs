// SPDX-License-Identifier: CC0-1.0

//! Retired: the premise this suite was written on — that a call omitting `ClientToken` is
//! served — is not this service's rule. A call that is idempotent on that token REQUIRES a
//! usable value in it: a request that states none, the member OMITTED or stated with a value of
//! zero length, is refused `400` `InvalidInputException` whose whole `Message` is `ClientToken
//! is required`, decided from the request alone and so answered before the resource the request
//! names is resolved. Recorded behaviour of this service answers that refusal for a create
//! carrying no such value, the creates of a bus, of an EventSource and of a subscriber alike;
//! the model leaves the member `@idempotencyToken` rather than `@required` and documents that
//! "The SDK generates one automatically when the field is omitted", so a code-generated client
//! never meets the refusal and a request that reaches the service without the member is the one
//! it refuses.
//!
//! Where this suite's cases live now: `crate::an_idempotency_token_is_required` drives the whole
//! rule over every call that takes the member — the three creates and the rotation of a webhook
//! credential — in both ways of stating no value and whether or not the resource the request
//! names is there, with the complement (the same call stating a usable token is served and its
//! resource read back through its own Describe);
//! `crate::a_create_states_its_client_token_or_writes_nothing` drives it over the payloads a
//! create can carry and what a refused create leaves behind;
//! `crate::idempotency_token_value_boundary` keeps the values the member may carry; and the
//! delivery a served create makes possible is pinned by `crate::subscriber_delivery` and
//! `crate::put_events_mixed_batch_delivery`.
