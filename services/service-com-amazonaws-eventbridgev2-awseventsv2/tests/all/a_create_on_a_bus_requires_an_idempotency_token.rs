// SPDX-License-Identifier: CC0-1.0

//! Retired: the cases this suite drove live in `crate::an_idempotency_token_is_required`,
//! which is where the rule about `ClientToken` lives, beside
//! `crate::idempotency_token_value_boundary` for the values that member may carry and
//! `crate::a_create_states_its_client_token_or_writes_nothing` for what a create refused for it
//! leaves behind.
//!
//! A call of this service that is idempotent on a token REQUIRES a usable value in that member:
//! a request that states none — the member omitted, or stated with a value of zero length — is
//! refused `400` `InvalidInputException` with the whole `Message` `ClientToken is required`,
//! decided from the request alone and so before the resource the request names is resolved.
//! That holds for every call that takes the member, the creates of a resource ON a bus
//! included, which is why such a create is NOT answered about the bus it names while the
//! parameter is missing. `crate::modelled_input_refusal` keeps the refusals the model's own
//! constraints declare.
