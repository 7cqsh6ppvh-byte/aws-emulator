// SPDX-License-Identifier: CC0-1.0

//! Retired: this suite's cases live in `crate::an_idempotency_token_is_required`, which pins
//! BOTH halves of the rule about this service's `ClientToken` member.
//!
//! The model marks the member `@idempotencyToken` and not `@required`, which is why a
//! code-generated client fills it in and why a request that OMITS it is a legal
//! non-idempotent call: it is served, and the only thing the absence costs the caller is
//! that no later retry can replay it. What the recorded wire refuses is the request that
//! STATES the member with no value in it — a parameter that is missing, answered `400`
//! `InvalidInputException` with the whole `Message` `ClientToken is required`, before the
//! resource the request names is resolved. That suite drives both over every call of this
//! service that takes the member, and carries on the one case of this suite that was never
//! about the absence: the operations that take no token at all, served without one.
//! `crate::modelled_input_refusal` keeps the refusals the model's own constraints declare.
