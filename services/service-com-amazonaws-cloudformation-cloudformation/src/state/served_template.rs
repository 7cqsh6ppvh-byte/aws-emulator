// SPDX-License-Identifier: CC0-1.0

//! WHICH document a read of a STACK's template answers, and at which stages.
//!
//! A stack is deployed from one document, and the operations that read a stack's template
//! (`GetTemplate`, `GetTemplateSummary`) answer from that same one — so the choice of
//! document is made HERE, once, rather than in each of them: a stack that was deployed
//! serves the body its deployment persisted, and a stack that holds no body of its own but
//! carries the change set that registered it (`Stack$ChangeSetId`) serves that change set's
//! template, which is the document the stack would be deployed from. Only a stack with
//! neither has no template at all, which is the one state "if the template doesn't exist, a
//! ValidationError is returned" is about.

use super::*;

/// The `Processed` stage of a served template: the document, or the reason there is none.
///
/// One value rather than a body beside a reason, so a stage that is unavailable for no stated
/// reason, or available with one, cannot be built at all.
#[derive(Debug, Clone)]
pub enum ProcessedStage {
    /// That body with the transforms it declares applied, which for a body declaring none is
    /// the body itself ("if the template doesn't include transforms, Original and Processed
    /// return the same template").
    Available(String),
    /// This service cannot compute that stage from the submitted body, and why — the
    /// condition an operation that can only answer the processed document reports as
    /// unimplemented rather than serving the unprocessed body as a processed one.
    Unavailable(String),
}

impl ProcessedStage {
    /// The stage a record reports: its processed body when it has one, else the reason it has
    /// none as that record states it.
    fn of(body: Option<&str>, reason: Option<&str>) -> Self {
        match body {
            Some(body) => Self::Available(body.to_string()),
            None => Self::Unavailable(reason.unwrap_or_default().to_string()),
        }
    }

    /// Whether this stage can be served, which is what a read ADVERTISES as available.
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available(_))
    }
}

/// The document a read of one stack's template serves, with the stages it can be served at.
///
/// Owned text rather than borrowed, so a caller can hand the store's lock back before it
/// parses a caller-sized body.
#[derive(Debug, Clone)]
pub struct ServedStackTemplate {
    /// The submitted body — the `Original` stage, served byte for byte as it was persisted.
    pub original: String,
    /// The `Processed` stage, or the reason there is none.
    pub processed: ProcessedStage,
}

impl ComAmazonawsCloudformationCloudformationState {
    /// The template a read of `stack`'s template answers, or `None` when no document exists
    /// for it anywhere: neither a deployed body of its own nor a change set that would
    /// deploy one.
    ///
    /// `region` is the Region the reading request was signed for, which is the Region the
    /// stack's change sets belong to ([`Self::resolve_change_set`]).
    pub fn served_stack_template(
        &self,
        region: &str,
        stack: &StoredStack,
    ) -> Option<ServedStackTemplate> {
        if let Some(original) = &stack.template_body {
            return Some(ServedStackTemplate {
                original: original.clone(),
                processed: ProcessedStage::of(
                    stack.processed_stage_body(),
                    stack.processed_template.unavailable_reason(),
                ),
            });
        }
        // No body of its own: the document the stack would be deployed from is the one the
        // change set it carries submitted, which is what a client whose first deploy goes
        // through the change-set path reads before it executes that plan.
        let change_set = self.resolve_change_set(region, stack.change_set_id.as_deref()?, None)?;
        Some(ServedStackTemplate {
            original: change_set.template_body.clone(),
            processed: ProcessedStage::of(
                change_set.processed_template_body(),
                change_set.processed_template.unavailable_reason(),
            ),
        })
    }
}
