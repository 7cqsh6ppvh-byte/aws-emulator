// SPDX-License-Identifier: CC0-1.0

//! Retired: this suite's cases live in `crate::an_idempotency_token_is_required`, which pins
//! the whole rule about this service's `ClientToken` member.
//!
//! The model marks the member `@idempotencyToken` and not `@required`, which is why a
//! code-generated client fills it in. A call that takes it is idempotent ON the token it
//! carries, so a request carrying no value in the member — omitted, or stated with no value
//! in it — is a parameter that is missing: the recorded wire answers `400`
//! `InvalidInputException` with the whole `Message` `ClientToken is required`, before the
//! resource the request names is resolved. That suite drives the rule over every call of this
//! service that takes the member, and carries on the one case of this suite that was never
//! about the token: the operations that take none at all, served without one.
//! `crate::modelled_input_refusal` keeps the refusals the model's own constraints declare.
