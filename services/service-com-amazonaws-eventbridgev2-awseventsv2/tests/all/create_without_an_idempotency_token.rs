// SPDX-License-Identifier: CC0-1.0

//! Retired: this suite's cases live in `crate::an_idempotency_token_is_required` and
//! `crate::a_call_omitting_the_idempotency_token_is_served`, which pin the whole rule about
//! this service's `ClientToken` member.
//!
//! The model marks the member `@idempotencyToken` and not `@required`, which is why a
//! code-generated client fills it in — and why a call that OMITS it is served: the call is
//! simply not idempotent on a token. That holds for every call that takes the member, the
//! creates of a resource ON a bus included. A request that STATES the member with a value of
//! zero length states no value for the parameter the call is idempotent ON, which is that
//! parameter missing: `400` `InvalidInputException` with the whole `Message`
//! `ClientToken is required`, before the resource the request names is resolved. Those suites
//! drive both readings over every call of this service that takes the member, and carry on
//! the one case of this suite that was never about the token: the operations that take none at
//! all, served without one. `crate::modelled_input_refusal` keeps the refusals the model's own
//! constraints declare.
