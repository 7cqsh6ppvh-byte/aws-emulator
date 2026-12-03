// SPDX-License-Identifier: CC0-1.0

//! `KnowledgeBaseData` and `KnowledgeBaseSummary`: the two shapes every answer that
//! reports a knowledge base is built from — `CreateKnowledgeBase`, `GetKnowledgeBase` and
//! the template-URI mutations report the first, `ListKnowledgeBases` the second.
//!
//! These are the ONE declaration of each in this crate, so what they declare is what every
//! read and write of a knowledge base reports.
//!
//! They are declared here rather than beside the other shared shapes because AWS answers
//! with two members the published model snapshot does not declare, and that snapshot is
//! kept as shipped (see `smithy-model/LOCAL-ADDITIONS.md`):
//!
//! * `lastModifiedTime` — when the knowledge base was last written, as an epoch-seconds
//!   timestamp (the `restJson1` default for a timestamp that declares no format);
//! * `lastModifiedRegion` — the Region that write was served in.
//!
//! Both are what the CURRENT model of this same endpoint declares on both shapes
//! (`smithy_query(query="shape",shape="KnowledgeBaseData",model_path="services/service-com-amazonaws-qconnect-wisdomservice/smithy-model/com-amazonaws-qconnect-wisdomservice.json")`:
//! `lastModifiedTime` targets `Timestamp` and `lastModifiedRegion` targets `AwsRegion`,
//! length 8..31, pattern `^[a-z]{2}(-[a-z]+){1,2}(-[0-9])?$`), and the overlay restates
//! that declaration rather than inventing one.
//!
//! So the types are generated, like every other modelled shape, from a model file — the
//! small overlay `smithy-model/local-additions.json`, which restates the members the
//! snapshot declares with their own targets, so every constraint and the
//! `@timestampFormat` of `lastContentModificationTime` are captured exactly as the
//! snapshot spells them, and adds the two members AWS carries. Nothing about the wire is
//! hand-written: the member names, the shape ids and the traits all come from that file.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/local-additions.json");

#[smithy_macros::smithy(shape = "com.amazonaws.wisdom#KnowledgeBaseData")]
#[derive(Debug, Clone, Default)]
pub struct KnowledgeBaseData {
    pub knowledge_base_id: String,
    pub knowledge_base_arn: String,
    pub name: String,
    pub knowledge_base_type: String,
    pub status: String,
    pub last_content_modification_time: Option<::aws_smithy_types::DateTime>,
    pub source_configuration: Option<SourceConfiguration>,
    pub rendering_configuration: Option<RenderingConfiguration>,
    pub server_side_encryption_configuration: Option<ServerSideEncryptionConfiguration>,
    pub description: Option<String>,
    pub tags: Option<std::collections::HashMap<String, String>>,
    /// The first member the snapshot does not declare: when this record was last written
    /// (`crate::state::KnowledgeBase::modified_at`).
    pub last_modified_time: Option<::aws_smithy_types::DateTime>,
    /// The second: the Region that write was served in, read off the record's own ARN
    /// (`crate::state::arn_region`).
    pub last_modified_region: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.wisdom#KnowledgeBaseSummary")]
#[derive(Debug, Clone, Default)]
pub struct KnowledgeBaseSummary {
    pub knowledge_base_id: String,
    pub knowledge_base_arn: String,
    pub name: String,
    pub knowledge_base_type: String,
    pub status: String,
    pub source_configuration: Option<SourceConfiguration>,
    pub rendering_configuration: Option<RenderingConfiguration>,
    pub server_side_encryption_configuration: Option<ServerSideEncryptionConfiguration>,
    pub description: Option<String>,
    pub tags: Option<std::collections::HashMap<String, String>>,
    /// The same two members, reported from the same record, so a listing and a read of one
    /// knowledge base cannot disagree about when or where it last changed.
    pub last_modified_time: Option<::aws_smithy_types::DateTime>,
    pub last_modified_region: Option<String>,
}
