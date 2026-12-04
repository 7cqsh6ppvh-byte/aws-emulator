// SPDX-License-Identifier: CC0-1.0

//! Retired: this suite's cases live in `crate::an_idempotency_token_is_required`, which pins
//! the whole rule about this service's `ClientToken` member.
//!
//! The model marks the member `@idempotencyToken` and not `@required`, which is why a
//! code-generated client fills it in — and why the create of an event bus that OMITS it is
//! served: the call is simply not idempotent on a token. A create of a resource ON a bus
//! requires the parameter it is idempotent on and is refused for it
//! (`crate::a_create_on_a_bus_requires_an_idempotency_token`). A request that STATES the
//! member with a value of zero
//! length states no value for the parameter the call is idempotent ON, which is that
//! parameter missing: `400` `InvalidInputException` with the whole `Message`
//! `ClientToken is required`, before the resource the request names is resolved. That suite
//! drives both readings over every call of this service that takes the member, and carries on
//! the one case of this suite that was never about the token: the operations that take none at
//! all, served without one. `crate::modelled_input_refusal` keeps the refusals the model's own
//! constraints declare.
