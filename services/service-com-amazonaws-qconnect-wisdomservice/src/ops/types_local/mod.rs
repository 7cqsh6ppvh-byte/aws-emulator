// SPDX-License-Identifier: CC0-1.0

//! The declaration of this service's HAND-AUTHORED type modules.
//!
//! WHY THIS MODULE EXISTS. Two of this service's type modules are written by hand
//! rather than rendered from the model snapshot:
//!
//! * `types/quick_response_data_types.rs` — the one `QuickResponseData` type of this
//!   crate, declared from the overlay model beside the snapshot because AWS answers
//!   with a member the snapshot does not declare
//!   (`smithy-model/LOCAL-ADDITIONS.md`);
//! * `types/start_content_upload_request_types.rs` — the one `StartContentUploadInput`
//!   type of this crate, declared from that same overlay because AWS accepts a media
//!   type the snapshot's `contentType` pattern does not admit.
//!
//! What cannot live in `types/mod.rs` is its DECLARATION. That file carries
//! `@generated`: a model update rewrites it from the model and lists exactly the
//! modules the generator rendered, so a refresh drops every hand-authored module's
//! `mod` line from it and the crate stops building. The `mod` line lives here
//! instead, in a module the generator does not write, declared from
//! `src/service.rs`: the one file this crate's scaffold emits once and never
//! regenerates.
//!
//! The module keeps its file where it is (a file at a generated path without the
//! `@generated` marker is hand-written, and an update neither overwrites nor deletes
//! one), so the `#[path]` below points back into `types/`. Every shape is declared
//! exactly once across this module and the rendered ones, and the generated
//! `shared_types.rs` re-exports the type, so `use super::types::*` in a handler
//! resolves it exactly as it resolves a rendered shape.

/// The `QuickResponseData` every quick-response write and read answers with, declared
/// from the overlay model so the member the snapshot omits reaches the wire.
#[path = "../types/quick_response_data_types.rs"]
pub mod quick_response_data_types;

/// The `StartContentUploadInput` the upload start is validated against, declared from the
/// overlay model so the media types the snapshot's pattern omits are accepted and quoted.
#[path = "../types/start_content_upload_request_types.rs"]
pub mod start_content_upload_request_types;

#[allow(unused_imports)]
pub use quick_response_data_types::*;
#[allow(unused_imports)]
pub use start_content_upload_request_types::*;
