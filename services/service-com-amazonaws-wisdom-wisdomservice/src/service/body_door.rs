// SPDX-License-Identifier: CC0-1.0

//! The layer ahead of this endpoint's handlers that validates a request's JSON BODY, and
//! what it answers for a body it will not accept.
//!
//! This endpoint does not state every constraint refusal in its modelled wording. A value
//! the request carries in its BODY that is outside a bound the operation's input schema
//! carries — a string or collection `@length`, or an enumerated type's value set — is
//! refused by the layer AHEAD of the service: HTTP 400 with the error code
//! [`BAD_REQUEST_EXCEPTION`], a shape no operation of either model of this endpoint
//! declares, and the fixed sentence [`INVALID_REQUEST_BODY`], which names neither the
//! member nor the value nor the bound.
//!
//! Everything else stays with the service, which states it in the modelled
//! `ValidationException` with AWS's constraint-violation sentence
//! (`crate::service::EmulatedService::override_refusal`): a value outside a declared
//! `@pattern` — the recorded refusal of an unsupported content media type quotes the
//! expression and the value, so that class is the service's own — an absent `@required`
//! member, a `@range`, and every value the request carries OUTSIDE its body (a path label,
//! a query parameter) whatever bound it broke. A request that breaks a class from each side
//! is left whole to the service, so no message is half in one voice and half in the other.
//!
//! The rule, the violations it reads, the envelope it answers in and the WORDING are the
//! shared ones ([`::service_common::front_door`]), which is also the only layer that can
//! place a violation: the refusal seam is handed the violations alone, with no operation, so
//! it cannot tell a body member from one bound to the URI, while a door wrapped around ONE
//! operation reads each violated member's binding off that operation's own input schema.
//! This module holds only the per-service half — the table of operations served behind the
//! door.
//!
//! The Amazon Q in Connect view of this SAME endpoint
//! (`services/service-com-amazonaws-qconnect-wisdomservice`), which is the view the shared
//! `wisdom` key is served from, serves its operations behind its own table and the SAME
//! shared wording: the two are one endpoint, so a client cannot get a different code or
//! sentence for the same body depending on which key it addressed.

use ::service_common::front_door::{length_or_enum_body, FrontDoorTable};
use ::smithy_server_runtime::OperationRoutingTable;
use ::std::sync::Arc;

/// Every modelled operation of this service, each wrapped in the shared front door and
/// keyed by its own modelled name (which [`FrontDoorTable`] reads off the operation), so the
/// rule is applied by ONE code path rather than per operation.
///
/// The WORDING is the shared one too
/// ([`::service_common::front_door::length_or_enum_body`]): it answers for the two classes
/// the recorded body validator refuses — a `@length` bound and an enumerated type's value
/// set — with the code and the sentence that layer states, and declines every other class
/// (a `@pattern`, an absent `@required` member, a `@range`) so such a refusal is left whole
/// to the service behind the door. The Amazon Q in Connect view of this one endpoint passes
/// the same function, which is what makes the two word a refused body identically by
/// construction; only the table of operations is per crate.
///
/// An operation that binds nothing to the body — a read whose only member is its path label
/// — simply never has a body violation to find, which the door reads off its input schema,
/// so it is served here too and nothing has to decide which operations to list.
pub fn table<Eng: Send + Sync + 'static>(engine: &Arc<Eng>) -> OperationRoutingTable {
    let mut door = FrontDoorTable::worded(length_or_enum_body);
    door.serve(crate::ops::create_assistant::CreateAssistant::new(Arc::clone(engine)))
        .serve(crate::ops::create_assistant_association::CreateAssistantAssociation::new(
            Arc::clone(engine),
        ))
        .serve(crate::ops::create_content::CreateContent::new(Arc::clone(engine)))
        .serve(crate::ops::create_knowledge_base::CreateKnowledgeBase::new(Arc::clone(engine)))
        .serve(crate::ops::create_quick_response::CreateQuickResponse::new(Arc::clone(engine)))
        .serve(crate::ops::create_session::CreateSession::new(Arc::clone(engine)))
        .serve(crate::ops::delete_assistant::DeleteAssistant::new(Arc::clone(engine)))
        .serve(crate::ops::delete_assistant_association::DeleteAssistantAssociation::new(
            Arc::clone(engine),
        ))
        .serve(crate::ops::delete_content::DeleteContent::new(Arc::clone(engine)))
        .serve(crate::ops::delete_import_job::DeleteImportJob::new(Arc::clone(engine)))
        .serve(crate::ops::delete_knowledge_base::DeleteKnowledgeBase::new(Arc::clone(engine)))
        .serve(crate::ops::delete_quick_response::DeleteQuickResponse::new(Arc::clone(engine)))
        .serve(crate::ops::get_assistant::GetAssistant::new(Arc::clone(engine)))
        .serve(crate::ops::get_assistant_association::GetAssistantAssociation::new(Arc::clone(
            engine,
        )))
        .serve(crate::ops::get_content::GetContent::new(Arc::clone(engine)))
        .serve(crate::ops::get_content_summary::GetContentSummary::new(Arc::clone(engine)))
        .serve(crate::ops::get_import_job::GetImportJob::new(Arc::clone(engine)))
        .serve(crate::ops::get_knowledge_base::GetKnowledgeBase::new(Arc::clone(engine)))
        .serve(crate::ops::get_quick_response::GetQuickResponse::new(Arc::clone(engine)))
        .serve(crate::ops::get_recommendations::GetRecommendations::new(Arc::clone(engine)))
        .serve(crate::ops::get_session::GetSession::new(Arc::clone(engine)))
        .serve(crate::ops::list_assistant_associations::ListAssistantAssociations::new(
            Arc::clone(engine),
        ))
        .serve(crate::ops::list_assistants::ListAssistants::new(Arc::clone(engine)))
        .serve(crate::ops::list_contents::ListContents::new(Arc::clone(engine)))
        .serve(crate::ops::list_import_jobs::ListImportJobs::new(Arc::clone(engine)))
        .serve(crate::ops::list_knowledge_bases::ListKnowledgeBases::new(Arc::clone(engine)))
        .serve(crate::ops::list_quick_responses::ListQuickResponses::new(Arc::clone(engine)))
        .serve(crate::ops::list_tags_for_resource::ListTagsForResource::new(Arc::clone(engine)))
        .serve(crate::ops::notify_recommendations_received::NotifyRecommendationsReceived::new(
            Arc::clone(engine),
        ))
        .serve(crate::ops::query_assistant::QueryAssistant::new(Arc::clone(engine)))
        .serve(crate::ops::remove_knowledge_base_template_uri::RemoveKnowledgeBaseTemplateUri::new(
            Arc::clone(engine),
        ))
        .serve(crate::ops::search_content::SearchContent::new(Arc::clone(engine)))
        .serve(crate::ops::search_quick_responses::SearchQuickResponses::new(Arc::clone(engine)))
        .serve(crate::ops::search_sessions::SearchSessions::new(Arc::clone(engine)))
        .serve(crate::ops::start_content_upload::StartContentUpload::new(Arc::clone(engine)))
        .serve(crate::ops::start_import_job::StartImportJob::new(Arc::clone(engine)))
        .serve(crate::ops::tag_resource::TagResource::new(Arc::clone(engine)))
        .serve(crate::ops::untag_resource::UntagResource::new(Arc::clone(engine)))
        .serve(crate::ops::update_content::UpdateContent::new(Arc::clone(engine)))
        .serve(crate::ops::update_knowledge_base_template_uri::UpdateKnowledgeBaseTemplateUri::new(
            Arc::clone(engine),
        ))
        .serve(crate::ops::update_quick_response::UpdateQuickResponse::new(Arc::clone(engine)));
    door.finish()
}
