// SPDX-License-Identifier: CC0-1.0

//! Retired: the cases this suite drove live in `crate::an_idempotency_token_is_required`,
//! which is where the rule about a STATED `ClientToken` lives, beside
//! `crate::a_call_omitting_the_idempotency_token_is_served` for the member omitted and
//! `crate::idempotency_token_value_boundary` for the values that member may carry.
//!
//! A call of this service that is idempotent on a token requires a usable value wherever the
//! request STATES that member: a request that states it with a value of zero length is refused
//! `400` `InvalidInputException` with the whole `Message` `ClientToken is required`, decided
//! from the request alone and so before the resource the request names is resolved. That holds
//! for every call that takes the member, the creates of a resource ON a bus included, which is
//! why such a create is NOT answered about the bus it names while the parameter is missing. A
//! request that OMITS the member asks for no idempotency and is served.
//! `crate::modelled_input_refusal` keeps the refusals the model's own constraints declare.
