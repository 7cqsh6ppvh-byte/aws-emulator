// SPDX-License-Identifier: CC0-1.0

//! The two shapes that report the SIZE of a layer archive, as AWS carries them on the wire:
//! the `Content` of a layer version and the entry a function's configuration reports for a
//! layer mounted into it.
//!
//! Lambda measures two sizes for one ".zip file archive": the archive as stored, and its
//! contents once expanded — the quantity the unzipped-deployment-package ceiling is
//! measured against. AWS answers BOTH shapes with a member for the expanded one,
//! `UncompressedCodeSize`, so a client can sum the layers of a function against that ceiling
//! without expanding anything itself. The published model snapshot in this crate's
//! `smithy-model/` declares neither shape with that member, so both are declared HERE rather
//! than beside the other shapes several operations reach — generated, like every modelled
//! shape in this crate, from the small overlay model `smithy-model/local-additions.json`,
//! which restates each shape with the member AWS answers with and with every other member
//! against the snapshot's own targets, so each length and pattern constraint is captured
//! exactly as the snapshot spells it. Nothing about the wire is hand-written: the member
//! names, the shape ids and the constraints all come from that file.
//!
//! What the member CARRIES is not decided here. A layer MOUNTED into a function reports the
//! measurement taken when it was resolved
//! ([`crate::state::FunctionLayer::uncompressed_code_size`]), so an archive this emulator
//! holds no bytes for reports 0 exactly as its stored size does; a layer VERSION's own report
//! leaves the member at its default, which is what Lambda answers there
//! ([`crate::state::LayerVersionRecord::content`]).
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/local-additions.json");

/// A layer version's archive: where it is served from, its digest, its stored size, the
/// expanded-size member and what signed it, beside the Amazon S3 object it resolved to.
#[smithy_macros::smithy(shape = "com.amazonaws.lambda#LayerVersionContentOutput")]
#[derive(Debug, Clone, Default)]
pub struct LayerVersionContentOutput {
    pub location: Option<String>,
    pub code_sha256: Option<String>,
    pub code_size: i64,
    pub uncompressed_code_size: i64,
    pub signing_profile_version_arn: Option<String>,
    pub signing_job_arn: Option<String>,
    pub resolved_s3_object: Option<ResolvedS3Object>,
}

/// One layer mounted into a function's execution environment, as the function's
/// configuration reports it: the version's ARN, both of its sizes and what signed it.
#[smithy_macros::smithy(shape = "com.amazonaws.lambda#Layer")]
#[derive(Debug, Clone, Default)]
pub struct Layer {
    pub arn: Option<String>,
    pub code_size: i64,
    pub uncompressed_code_size: i64,
    pub signing_profile_version_arn: Option<String>,
    pub signing_job_arn: Option<String>,
}
