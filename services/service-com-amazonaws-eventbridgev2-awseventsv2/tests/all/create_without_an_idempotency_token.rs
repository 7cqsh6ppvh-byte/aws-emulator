// SPDX-License-Identifier: CC0-1.0

//! Retired: the rule this suite used to pin — that a create of this service stating no
//! `ClientToken` is SERVED and mints its resource — is not this service's.
//!
//! The model marks the member `@idempotencyToken` and not `@required`, which is why a
//! code-generated client fills it in, but the recorded wire shows the service REQUIRING a
//! value in it: a create that states none is refused `400` `InvalidInputException` with the
//! whole `Message` `ClientToken is required`, before the bus the request names is resolved.
//! `crate::an_idempotency_token_is_required` pins that, over every call of this service that
//! takes the token and each way a request states no value in it, and carries on the one case
//! of this suite that was never about the absence: the operations that take no token at all,
//! served without one. `crate::modelled_input_refusal` keeps the refusals the model's own
//! constraints declare.
