// SPDX-License-Identifier: CC0-1.0

//! The LISTING of the account's retrieval instructions: what `ListRetrievalInstructions`
//! enumerates, the order it reports it in, the page it hands out and the cursor a page
//! resumes from.
//!
//! The operation is documented "Lists the retrieval instructions in the caller's account.
//! Results are paginated", with an optional `status` that returns "only instructions with
//! this availability status" — so the enumeration is every stored instruction, narrowed by
//! that status when the request names one, reported as the modelled
//! `RetrievalInstructionSummary` ("A summary of a retrieval instruction, without the
//! content").
//!
//! The order is the one every other account-wide listing of this service pages over: when
//! the instruction was created, ties broken by its minted id, neither of which ever changes
//! — which is what lets a page resume exactly after the one before it even if the
//! instruction it stopped at has since been deleted.

use super::*;

use crate::ops::types::RetrievalInstructionSummary;

/// The most retrieval instructions one `ListRetrievalInstructions` page reports when the
/// request names no `maxResults`.
///
/// CHOSEN, not documented: the modelled `RetrievalInstructionMaxResults` publishes only
/// `range 1..` and states that "the effective upper bound is enforced service-side", so
/// nothing in the model fixes a page size. It is set to the number of instructions this
/// store holds ([`RETRIEVAL_INSTRUCTION_QUOTA`]), so `maxResults` alone decides how short a
/// page is.
pub const MAX_RETRIEVAL_INSTRUCTIONS_PER_PAGE: usize = RETRIEVAL_INSTRUCTION_QUOTA;

impl RetrievalInstructionStatus {
    /// The status a modelled `RetrievalInstructionStatus` token names, or `None` when the
    /// token names none of them.
    ///
    /// The enum's values are refused at the request boundary, so a handler reaches this only
    /// with a token the model admits; it is what turns the `status` filter of
    /// `ListRetrievalInstructions` into the stored status it selects on.
    pub fn from_wire(token: &str) -> Option<Self> {
        match token {
            "INACTIVE" => Some(Self::Inactive),
            "ACTIVE" => Some(Self::Active),
            _ => None,
        }
    }
}

impl RetrievalInstructionRecord {
    /// This record as the modelled `RetrievalInstructionSummary`, which is what
    /// `ListRetrievalInstructions` reports: the instruction WITHOUT its content, every
    /// member read from the same stored value the full read reports it from, so a summary
    /// and a `GetRetrievalInstruction` of the same instruction never disagree.
    pub fn to_summary(&self) -> RetrievalInstructionSummary {
        RetrievalInstructionSummary {
            retrieval_instruction_id: self.retrieval_instruction_id.clone(),
            retrieval_instruction_arn: self.arn.clone(),
            name: self.name.clone(),
            status: self.status.as_wire().to_string(),
            last_transition_status: self.last_transition_status.as_wire().to_string(),
            created_at: to_date_time(self.created_at),
            updated_at: to_date_time(self.updated_at),
            description: self.description.clone(),
        }
    }

    /// The total order `ListRetrievalInstructions` pages the account's instructions over:
    /// when the instruction was created, ties broken by its minted id.
    fn sort_key(&self) -> (u128, &str) {
        (
            epoch_nanos(self.created_at),
            self.retrieval_instruction_id.as_str(),
        )
    }

    /// The `nextToken` a page ending at this instruction hands out.
    pub fn page_cursor(&self) -> String {
        let (created_at_nanos, retrieval_instruction_id) = self.sort_key();
        format!("{created_at_nanos}-{retrieval_instruction_id}")
    }
}

/// A `ListRetrievalInstructions` resume cursor, decoded back into the position in the
/// listing's order that it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetrievalInstructionPageCursor {
    created_at_nanos: u128,
    retrieval_instruction_id: String,
}

impl RetrievalInstructionPageCursor {
    /// Decode a `nextToken` a previous page handed out. `None` when the token was not
    /// produced by [`RetrievalInstructionRecord::page_cursor`] — only the one spelling that
    /// function writes names a position in this listing, so any other string is a token this
    /// service never issued.
    pub fn parse(token: &str) -> Option<Self> {
        let (created_at_nanos, retrieval_instruction_id) = parse_composite_cursor(token)?;
        Some(Self {
            created_at_nanos,
            retrieval_instruction_id: retrieval_instruction_id.to_string(),
        })
    }

    /// Whether `record` sorts after this cursor, i.e. belongs on the next page.
    fn precedes(&self, record: &RetrievalInstructionRecord) -> bool {
        (self.created_at_nanos, self.retrieval_instruction_id.as_str()) < record.sort_key()
    }
}

impl ComAmazonawsBedrockagentAmazonbedrockagentbuildtimelambdaState {
    /// One `ListRetrievalInstructions` page: the account's retrieval instructions after
    /// `cursor` in creation order, narrowed to `status` when the request named one, at most
    /// `page_size` of them, plus the token to resume from when more remain.
    ///
    /// Every instruction the store holds is reported, and an account holding none reports an
    /// empty listing — there is no instruction whose absence makes this a missing resource.
    pub fn page_of_retrieval_instructions(
        &self,
        status: Option<RetrievalInstructionStatus>,
        cursor: Option<&RetrievalInstructionPageCursor>,
        page_size: usize,
    ) -> (Vec<RetrievalInstructionSummary>, Option<String>) {
        let mut ordered: Vec<&RetrievalInstructionRecord> = self
            .retrieval_instructions
            .values()
            .filter(|record| status.is_none_or(|status| record.status == status))
            .filter(|record| cursor.is_none_or(|cursor| cursor.precedes(record)))
            .collect();
        ordered.sort_by(|left, right| left.sort_key().cmp(&right.sort_key()));

        let page: Vec<&RetrievalInstructionRecord> =
            ordered.iter().take(page_size.max(1)).copied().collect();
        let next_token = (ordered.len() > page.len())
            .then(|| page.last().map(|record| record.page_cursor()))
            .flatten();
        (
            page.iter().map(|record| record.to_summary()).collect(),
            next_token,
        )
    }
}
