// SPDX-License-Identifier: CC0-1.0

//! Retired: the rule this suite drove is not the one the service follows, and the reading
//! that replaces it lives in `crate::a_call_omitting_the_idempotency_token_is_served`.
//!
//! `ClientToken` is `@idempotencyToken` and not `@required`
//! (`smithy_query(query="shape", shape="ClientToken")`), which is why a code-generated client
//! fills it in: a request that OMITS the member states no idempotency at all, and EVERY call
//! of this service that takes the member — the creates of a bus, of an EventSource and of a
//! subscriber, and the rotation of a webhook credential — serves it as the non-idempotent call
//! it asks for. A create of a resource ON a bus is no exception, so its omission pre-empts
//! nothing: such a create naming a bus that is not there is still answered about the BUS.
//! What IS refused is a member STATED with a value of zero length — the parameter with nothing
//! in it — in the one wording of that refusal, and that reading is pinned by
//! `crate::an_idempotency_token_is_required` beside the suite named above.
