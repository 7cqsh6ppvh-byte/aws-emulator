// SPDX-License-Identifier: CC0-1.0

//! The assets an agent space is created HOLDING: this service's own built-in skills.
//!
//! An agent space arrives with the skills the service itself provides, in the same
//! way it arrives holding the service's on-call report goal
//! ([`super::GoalRecord::oncall_report`]): nothing of the create request makes them,
//! so a space listed straight after it was created already reports them. They are
//! ordinary stored assets of that space — the asset plane reads, lists, updates and
//! deletes them like any other — so the one thing this module owns is WHAT the
//! service provides and how an asset is built from it.
//!
//! A skill is a BUNDLE (`super::bundle`): its entry point describes the skill and
//! points at the files beside it, so a built-in skill is stored as that entry point,
//! carrying the skill's own description as its front matter — which is what makes
//! the name a read of the asset reports and the name its content declares the same
//! name.

use std::collections::BTreeMap;
use std::time::SystemTime;

use super::{
    AssetFileRecord, AssetRecord, ASSET_STATUS_ACTIVE, BUNDLE_NAME_MEMBER,
    INITIAL_ASSET_VERSION, SKILL_BUNDLE_ENTRY_POINT,
};
use crate::ops::types::{AssetFileBody, AssetIdentity};

/// The `assetType` of a skill: the catalogue entry whose item is a bundle of files
/// ([`super::ASSET_TYPE_RULES`], which names the type through this constant).
pub const ASSET_TYPE_SKILL: &str = "skill";

/// One skill this service provides every agent space: the name it is known by and
/// what an agent reading it is told to do.
#[derive(Debug)]
pub struct BuiltinSkill {
    /// The name the skill is known by, which is both its `metadata.name` and the
    /// name its entry point's front matter declares.
    pub name: &'static str,
    /// What the skill asks of the agent that reads it, as the body of its entry
    /// point.
    pub instructions: &'static str,
}

/// The skills every agent space is created holding.
///
/// CHOSEN wording, like the texts of the on-call report goal: these skills are the
/// service's own, so the model states nothing about the words they are described in.
/// What they name is the operational work this service does for an agent space, so a
/// client reading one back sees what the agent it is offered to would act on.
pub const BUILTIN_SKILLS: &[BuiltinSkill] = &[BuiltinSkill {
    name: "On-call operations",
    instructions: "Review the operational activity of this agent space: the \
         incidents, alarms and deployments of the period just ended, and the \
         follow-up each one needs.",
}];

/// The entry-point document of a built-in skill: the front-matter block naming the
/// skill, then what it asks of the agent that reads it.
///
/// Built from the skill's own name, so the name the asset's metadata carries and the
/// name its content declares ([`super::bundle_described_name`]) cannot disagree.
pub fn builtin_skill_document(skill: &BuiltinSkill) -> String {
    format!(
        "---\n{BUNDLE_NAME_MEMBER}: {}\n---\n\n{}\n",
        skill.name, skill.instructions
    )
}

/// One built-in skill as a stored asset of the agent space `agent_space_id`, under
/// the `asset_id` the store minted for it.
///
/// Created ready ([`ASSET_STATUS_ACTIVE`]) at its first revision, holding the one
/// file its entry point is, and attributed to the identity whose call brought the
/// agent space — and so this asset — into being.
pub fn builtin_skill_asset(
    skill: &BuiltinSkill,
    asset_id: String,
    agent_space_id: String,
    creator: AssetIdentity,
    now: SystemTime,
) -> AssetRecord {
    let mut metadata = ::std::collections::HashMap::new();
    metadata.insert(
        BUNDLE_NAME_MEMBER.to_string(),
        ::aws_smithy_types::Document::String(skill.name.to_string()),
    );
    AssetRecord {
        asset_id,
        agent_space_id,
        asset_type: ASSET_TYPE_SKILL.to_string(),
        metadata: ::aws_smithy_types::Document::Object(metadata),
        status: ASSET_STATUS_ACTIVE.to_string(),
        version: INITIAL_ASSET_VERSION,
        created_at: now,
        updated_at: now,
        version_created_at: now,
        files: BTreeMap::from([(
            SKILL_BUNDLE_ENTRY_POINT.to_string(),
            AssetFileRecord {
                path: SKILL_BUNDLE_ENTRY_POINT.to_string(),
                body: AssetFileBody::Text(builtin_skill_document(skill)),
                metadata: None,
                version: INITIAL_ASSET_VERSION,
                created_at: now,
                updated_at: now,
            },
        )]),
        prior_versions: BTreeMap::new(),
        // The content is this service's own, held here rather than imported from
        // anywhere: this emulator makes no outbound connections.
        source_url: None,
        // A skill is a bundle, so its content is a SET of files however many it
        // holds now: a further file can be created in it.
        content_is_one_file: false,
        creator,
        // Nothing has changed the skill yet, so it has no editor.
        editor: None,
    }
}
