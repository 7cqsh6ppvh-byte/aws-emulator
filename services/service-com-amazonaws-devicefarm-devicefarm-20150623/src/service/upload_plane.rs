// SPDX-License-Identifier: CC0-1.0

//! Intentionally empty, and no longer part of this crate: nothing declares this module.
//!
//! An upload's content used to be stored against a locator THIS service served. It is now
//! stored where the model says it is — "the presigned Amazon S3 URL that was used to store a
//! file using a PUT request" — so the address `CreateUpload` publishes is a presigned Amazon
//! S3 address of one object, served by the Amazon S3 this emulator holds, and the judgement
//! of what was stored lives with the rest of that concern in
//! `crate::state::upload_content`.
