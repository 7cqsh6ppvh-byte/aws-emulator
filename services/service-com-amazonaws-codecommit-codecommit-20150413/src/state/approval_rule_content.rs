// SPDX-License-Identifier: CC0-1.0

//! What an approval rule DOCUMENT has to say, and which defect a refusal of one names.
//!
//! CodeCommit's approval rule content — a template's `approvalRuleTemplateContent` and a
//! pull request's own `approvalRuleContent` alike — is a JSON document, not free text:
//! an object with a `Version` string, a non-empty `Statements` array whose every entry is
//! an `Approvers` statement carrying a positive `NumberOfApprovalsNeeded` and, where
//! present, an `ApprovalPoolMembers` array of strings, plus an optional
//! `DestinationReferences` array of strings (the structure the CodeCommit User Guide
//! documents for an approval rule template).
//!
//! A refusal of such a document names the DEFECT it carries, not the class: content that
//! is not a JSON object at all is reported as JSON that is not valid, while a well-formed
//! document that provides no version is reported as a version that is required and was
//! not provided — the two sentences a caller acts on differently, since the second one's
//! JSON is already correct. [`ApprovalRuleDocumentProblem`] is the one judging of a
//! document this crate makes, so every operation that stores one — minting a template,
//! replacing its content, creating a pull request's own rule — accepts exactly the same
//! documents and words the same refusal for each defect.
//!
//! What never reaches a caller is the JSON reader's own complaint ("key must be a string
//! at line 1 column 3"), whose offsets belong to whichever deserializer this emulator
//! links: the problem carries no text from the parser, so there is nothing to interpolate.

/// The approval-rule content schema version CodeCommit publishes for the
/// `approvalRuleTemplateContent` document (the `Version` member of every template body
/// in the CodeCommit User Guide's approval rule template examples).
pub const APPROVAL_RULE_TEMPLATE_VERSION: &str = "2018-11-08";

/// The only `Statements[].Type` CodeCommit's approval rule template schema defines.
pub const APPROVAL_RULE_STATEMENT_TYPE: &str = "Approvers";

/// `InvalidApprovalRuleTemplateContentException`'s message for a document that is not
/// parseable JSON at all: the sentence pair CodeCommit answers that defect with,
/// carrying nothing from the request and no diagnostic from whichever JSON reader
/// rejected the document.
///
/// `InvalidApprovalRuleContentException` — the code for a document submitted as a pull
/// request's OWN approval rule rather than as a template — is worded for the rule, in
/// [`INVALID_APPROVAL_RULE_CONTENT_MESSAGE`]: each sentence names the thing the caller
/// submitted.
pub const INVALID_APPROVAL_RULE_TEMPLATE_CONTENT_MESSAGE: &str =
    "The JSON in the approval rule template is not valid. Review the JSON and make sure it is \
     valid, and then try again.";

/// The same message worded for an approval RULE, which is what the caller submitted when
/// `InvalidApprovalRuleContentException` is raised.
pub const INVALID_APPROVAL_RULE_CONTENT_MESSAGE: &str =
    "The JSON in the approval rule is not valid. Review the JSON and make sure it is valid, and \
     then try again.";

/// `InvalidApprovalRuleTemplateContentException`'s message for a document that IS
/// well-formed JSON and provides no version: a FIXED sentence naming the member the
/// document owes, carrying nothing from the request.
///
/// A document's `Version` is what says which approval rule schema its statements are
/// written against, so a document without one is not a document this service failed to
/// parse — and telling a caller to review JSON that is already valid is the one thing
/// that refusal must not do.
pub const APPROVAL_RULE_TEMPLATE_VERSION_REQUIRED_MESSAGE: &str =
    "A version for the approval rule template is required, but no version was provided.";

/// The same message worded for an approval RULE, which is what the caller submitted when
/// `InvalidApprovalRuleContentException` is raised — the pairing every message about an
/// approval rule document takes here.
pub const APPROVAL_RULE_VERSION_REQUIRED_MESSAGE: &str =
    "A version for the approval rule is required, but no version was provided.";

/// What is wrong with an approval rule document, in the order this service finds it.
///
/// The defects are DISTINGUISHED because CodeCommit words a different sentence for each
/// (see the module docs): the parse comes first, then the version the document owes, then
/// everything the statements themselves have to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalRuleDocumentProblem {
    /// The content is not a JSON object: it does not parse, or it parses as something
    /// other than an object.
    NotJson,
    /// The document is well-formed and provides no version: no `Version` member at all,
    /// or one carrying nothing (`null`, or text that is empty or only whitespace).
    VersionMissing,
    /// The document provides a version and its statements are not ones this schema
    /// defines — an unsupported version, no statements, or a statement that does not
    /// state how many approvals it needs.
    Statements,
}

impl ApprovalRuleDocumentProblem {
    /// What `InvalidApprovalRuleTemplateContentException` says for this defect in a
    /// TEMPLATE's content.
    #[must_use]
    pub fn template_message(self) -> &'static str {
        match self {
            Self::VersionMissing => APPROVAL_RULE_TEMPLATE_VERSION_REQUIRED_MESSAGE,
            Self::NotJson | Self::Statements => INVALID_APPROVAL_RULE_TEMPLATE_CONTENT_MESSAGE,
        }
    }

    /// What `InvalidApprovalRuleContentException` says for this defect in a pull
    /// request's OWN approval rule content.
    #[must_use]
    pub fn rule_message(self) -> &'static str {
        match self {
            Self::VersionMissing => APPROVAL_RULE_VERSION_REQUIRED_MESSAGE,
            Self::NotJson | Self::Statements => INVALID_APPROVAL_RULE_CONTENT_MESSAGE,
        }
    }
}

/// What is wrong with `content` as an approval rule document, or `None` for a document
/// this service stores.
///
/// The ONE judging of such a document this crate makes, so no two operations can accept
/// different documents or word one defect differently.
#[must_use]
pub fn approval_rule_document_problem(content: &str) -> Option<ApprovalRuleDocumentProblem> {
    let Ok(document) = ::serde_json::from_str::<::serde_json::Value>(content) else {
        return Some(ApprovalRuleDocumentProblem::NotJson);
    };
    let Some(object) = document.as_object() else {
        return Some(ApprovalRuleDocumentProblem::NotJson);
    };

    // The version the document owes, before anything its statements say: a document
    // carrying no version at all, or a version carrying nothing, PROVIDED no version.
    match object.get("Version") {
        None => return Some(ApprovalRuleDocumentProblem::VersionMissing),
        Some(::serde_json::Value::Null) => {
            return Some(ApprovalRuleDocumentProblem::VersionMissing)
        }
        Some(::serde_json::Value::String(version)) if version.trim().is_empty() => {
            return Some(ApprovalRuleDocumentProblem::VersionMissing)
        }
        // A version that IS provided and is not this schema's is a document about
        // another schema, which is a defect of what the document says rather than a
        // version the caller left out.
        Some(version) => {
            if version.as_str() != Some(APPROVAL_RULE_TEMPLATE_VERSION) {
                return Some(ApprovalRuleDocumentProblem::Statements);
            }
        }
    }

    let Some(statements) = object
        .get("Statements")
        .and_then(::serde_json::Value::as_array)
    else {
        return Some(ApprovalRuleDocumentProblem::Statements);
    };
    if statements.is_empty() {
        return Some(ApprovalRuleDocumentProblem::Statements);
    }
    for statement in statements {
        let Some(statement) = statement.as_object() else {
            return Some(ApprovalRuleDocumentProblem::Statements);
        };
        if statement.get("Type").and_then(::serde_json::Value::as_str)
            != Some(APPROVAL_RULE_STATEMENT_TYPE)
        {
            return Some(ApprovalRuleDocumentProblem::Statements);
        }
        match statement
            .get("NumberOfApprovalsNeeded")
            .and_then(::serde_json::Value::as_i64)
        {
            Some(needed) if needed >= 1 => {}
            _ => return Some(ApprovalRuleDocumentProblem::Statements),
        }
        if let Some(members) = statement.get("ApprovalPoolMembers") {
            match members.as_array() {
                Some(members) if members.iter().all(::serde_json::Value::is_string) => {}
                _ => return Some(ApprovalRuleDocumentProblem::Statements),
            }
        }
    }

    if let Some(references) = object.get("DestinationReferences") {
        match references.as_array() {
            Some(references) if references.iter().all(::serde_json::Value::is_string) => {}
            _ => return Some(ApprovalRuleDocumentProblem::Statements),
        }
    }
    None
}

/// Is this `approvalRuleTemplateContent` a valid approval rule document?
///
/// The boolean form of [`approval_rule_document_problem`], for a caller that only has to
/// decide whether the document is one and not which sentence to refuse it with.
#[must_use]
pub fn is_approval_rule_template_content(content: &str) -> bool {
    approval_rule_document_problem(content).is_none()
}
