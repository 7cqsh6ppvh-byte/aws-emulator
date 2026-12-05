// SPDX-License-Identifier: CC0-1.0

//! Retired: this suite's cases live in `crate::an_idempotency_token_is_required`,
//! `crate::a_call_omitting_the_idempotency_token_is_served` and
//! `crate::idempotency_token_value_boundary`, which pin the whole rule about this service's
//! `ClientToken` member.
//!
//! A call that takes the member is idempotent ON it and requires a usable value WHEREVER the
//! request states it: a request that STATES the member with a value of zero length states that
//! parameter with nothing in it, which is the parameter missing: `400` `InvalidInputException`
//! with the whole `Message` `ClientToken is required`, before the resource the request names is
//! resolved. That holds for every call that takes the member, the creates of a resource ON a
//! bus included. A request that OMITS the member asks for no idempotency and is served. Those
//! suites drive both halves over every such call, and carry on the one case of this suite that
//! was never about the token: the operations that take none at all, served without one.
//! `crate::modelled_input_refusal` keeps the refusals the model's own constraints declare.
