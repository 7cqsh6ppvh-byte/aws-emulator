// SPDX-License-Identifier: CC0-1.0

//! The layer ahead of this endpoint's handlers that validates a request's JSON BODY, and
//! what it answers for a body it will not accept.
//!
//! This endpoint does not state every constraint refusal in its modelled wording, and WHICH
//! layer refuses one is a property of the OPERATION: each operation's recorded answer says
//! whether its body is refused ahead of the service or by the service itself, so the table
//! below names the operations served behind the door and the operations served in front of
//! it.
//!
//! For an operation served behind the door, a value the request carries in its BODY that is
//! outside a bound the operation's input schema carries — a string or collection `@length`,
//! or an enumerated type's value set — is refused by the layer AHEAD of the service: HTTP
//! 400 with the error code [`BAD_REQUEST_EXCEPTION`], a shape no operation of either model
//! of this endpoint declares, and the fixed sentence [`INVALID_REQUEST_BODY`], which names
//! neither the member nor the value nor the bound. That is the recorded answer to a create
//! whose name is past its `@length` maximum and to a search whose nested filter field is
//! outside its enumerated type.
//!
//! The CONTENT operations are recorded the other way: a `CreateContent` or `UpdateContent`
//! whose body breaks a modelled `@length` — a `metadata` map past its ten entries, a `title`
//! past its 255 characters — is refused by the operation's own modelled
//! `ValidationException`, carrying AWS's constraint-violation sentence (the violation count,
//! the member the offending value sat at, and the requirement it broke). They are therefore
//! NOT served behind the door; they are served in front of it, through the wrapper that
//! states the one half of that sentence the refusal seam cannot
//! ([`::service_common::submitted_collections`]): the value a clause about a COLLECTION is
//! about, which the framework's walk stores as a summary of the map's SIZE and AWS states as
//! the entries themselves.
//!
//! The RETRIEVAL and SESSION-MESSAGE operations are recorded that way too: a `Retrieve` whose
//! `retrievalQuery` is past its `@length` maximum and a `SendMessage` whose `type` is outside
//! its enumerated type are each refused by the operation's own modelled `ValidationException`
//! with that same sentence — which names the member the value sat at, the requirement it
//! broke and, for a member the model does not mark `@sensitive`, the value itself — and not
//! with the door's fixed sentence. They are served in front of the door ([`serve_modelled`]),
//! so EVERY constraint refusal of those two operations is the service's own, whichever class
//! was broken and wherever the value travelled.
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
//! The legacy Amazon Connect Wisdom view of this SAME endpoint
//! (`services/service-com-amazonaws-wisdom-wisdomservice`) serves its operations behind its
//! own table and the SAME shared wording: the two are one endpoint, so a client cannot get a
//! different code or sentence for the same body depending on which key it addressed.

use ::service_common::front_door::{length_or_enum_body, FrontDoor, FrontDoorTable};
use ::service_common::submitted_collections::{
    in_hashed_entry_order, QuotingSubmittedCollections, StatedClause,
};
use ::service_common::validation::SubmittedEcho;
use ::smithy_server_runtime::{Operation, OperationRoutingTable, Refused, Violation, ViolationKind};
use ::std::sync::Arc;

use super::content_route::ContentRouteAuthorized;

/// How the door words a refused body for an operation whose recorded refusal of a value
/// outside an enumerated set is the SERVICE's own: the shared wording narrowed to the one
/// class it still answers for.
///
/// Which layer refuses an out-of-set enum value is a fact about the OPERATION, recorded per
/// operation: the body validator ahead of the service answers for most of this endpoint's
/// enumerated members ([`length_or_enum_body`]), while `StartImportJob`'s `importJobType` is
/// refused by the service itself, with the modelled `ValidationException` and AWS's
/// constraint sentence naming the member, the rejected value and the admissible set. An
/// operation served behind this wording leaves that class whole to the service behind the
/// door — which is what renders it
/// (`crate::service::EmulatedService::override_refusal`) — and keeps the shared wording for
/// a `@length` bound, so one operation differing on one class does not reword any other.
fn length_body(refused: &[(Violation, SubmittedEcho)]) -> Option<Refused> {
    let states_its_own_set = refused
        .iter()
        .any(|(violation, _)| matches!(violation.kind, ViolationKind::EnumValue(_)));
    if states_its_own_set {
        return None;
    }
    length_or_enum_body(refused)
}

/// Serve one operation behind a door this table words differently, under the same modelled
/// name [`FrontDoorTable::serve`] would file it under.
fn serve_worded<O: Operation + ::smithy_server_runtime::ErasedOperation + 'static>(
    table: &mut OperationRoutingTable,
    operation: O,
    wording: ::service_common::front_door::BodyWording,
) {
    table.add_operation(O::NAME, Box::new(FrontDoor::worded(operation, wording)));
}

/// Serve one operation IN FRONT of the door, under the same modelled name
/// [`FrontDoorTable::serve`] would file it under: the operation is handed the request
/// untouched, so every constraint its input declares is refused by the service itself
/// (`crate::service::EmulatedService::override_refusal`) in the modelled
/// `ValidationException` with AWS's constraint-violation sentence.
///
/// For an operation whose own recorded refusal of a body value outside a `@length` bound or
/// an enumerated type's value set is that modelled sentence rather than the door's fixed
/// one. Nothing is reworded here: the operation simply never passes the layer whose words
/// are not its recorded ones.
fn serve_modelled<O: Operation + ::smithy_server_runtime::ErasedOperation + 'static>(
    table: &mut OperationRoutingTable,
    operation: O,
) {
    table.add_operation(O::NAME, Box::new(operation));
}

/// Serve one content operation behind the authorization stage ahead of its door
/// ([`ContentRouteAuthorized`]), under the same modelled name.
fn serve_authorized<O: Operation + ::smithy_server_runtime::ErasedOperation + 'static>(
    table: &mut OperationRoutingTable,
    operation: O,
) {
    table.add_operation(
        O::NAME,
        Box::new(ContentRouteAuthorized::<O, _>::new(FrontDoor::worded(
            operation,
            length_or_enum_body,
        ))),
    );
}

/// Serve one content operation in FRONT of the door ([`serve_quoting`]) and behind the
/// authorization stage ahead of THAT, under the same modelled name: the two layers an
/// operation needs when its own recorded answers put it in front of the door and its route
/// carries a `contentId`.
fn serve_authorized_quoting<O: Operation + ::smithy_server_runtime::ErasedOperation + 'static>(
    table: &mut OperationRoutingTable,
    operation: O,
) {
    table.add_operation(
        O::NAME,
        Box::new(ContentRouteAuthorized::<O, _>::new(
            QuotingSubmittedCollections::new(operation, stated_clause()),
        )),
    );
}

/// The error code every operation of this model declares for input it will not accept, and
/// the only constraint-refusal code any of them declares
/// (`smithy_query(query="operation",operation="CreateContent,UpdateContent")`).
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// What this endpoint states about a constraint clause of the operations served IN FRONT of
/// the door: the modelled error code the refusal carries, and the order a quoted map's
/// entries are stated in.
///
/// A map reaches the layer that refuses it as a TABLE keyed on each entry's own key, not as
/// the list the request wrote, so the order the clause states its entries in is the order
/// that table is walked ([`in_hashed_entry_order`], the tree's one derivation of it) rather
/// than the order they were sent in: the recorded refusal of an eleven-entry `metadata` map
/// states the entries in that order, and the order the request carried them in is not a
/// property of the value that was refused.
fn stated_clause() -> StatedClause {
    StatedClause::under(VALIDATION_EXCEPTION).ordering_entries(in_hashed_entry_order)
}

/// Serve `operation` in FRONT of the door, so a clause about a bounded COLLECTION member of
/// its input quotes the collection the request submitted rather than the walk's own summary
/// of that collection's size.
///
/// A request this wrapper does not refuse is handed to the operation untouched, so every
/// other refusal of it — a `@pattern`, a `@range`, an absent `@required` member, a value
/// bound to the URI — is still the service's own
/// (`crate::service::EmulatedService::override_refusal`).
fn serve_quoting<O: Operation + ::smithy_server_runtime::ErasedOperation + 'static>(
    table: &mut OperationRoutingTable,
    operation: O,
) {
    table.add_operation(
        O::NAME,
        Box::new(QuotingSubmittedCollections::new(operation, stated_clause())),
    );
}

/// Every modelled operation of this service, each served where its OWN recorded answer puts
/// it and keyed by its own modelled name, so the rule is applied by ONE code path rather
/// than per operation.
///
/// Behind the door: the WORDING is the shared one
/// ([`::service_common::front_door::length_or_enum_body`]): it answers for the two classes
/// the recorded body validator refuses — a `@length` bound and an enumerated type's value
/// set — with the code and the sentence that layer states, and declines every other class
/// (a `@pattern`, an absent `@required` member, a `@range`) so such a refusal is left whole
/// to the service behind the door. Both views of this one endpoint pass it, which is what
/// makes them word a refused body identically by construction.
///
/// An operation that binds nothing to the body — a read whose only member is its path label
/// — simply never has a body violation to find, which the door reads off its input schema,
/// so it is served there too and nothing has to decide which of those to list.
///
/// In FRONT of the door: the content operations ([`serve_quoting`], which also quotes the
/// collection a clause about one is about) and the retrieval and session-message write
/// ([`serve_modelled`]), whose recorded answer to a body outside a modelled `@length` bound
/// or an enumerated type's value set is the operation's own modelled `ValidationException`
/// with AWS's constraint-violation sentence. They are the only ones listed by hand, each
/// beside the recording that puts it there.
pub fn table<Eng: Send + Sync + 'static>(engine: &Arc<Eng>) -> OperationRoutingTable {
    let mut door = FrontDoorTable::worded(length_or_enum_body);
    door.serve(crate::ops::activate_message_template::ActivateMessageTemplate::new(Arc::clone(
        engine,
    )))
    .serve(crate::ops::create_ai_agent::CreateAIAgent::new(Arc::clone(engine)))
    .serve(crate::ops::create_ai_agent_version::CreateAIAgentVersion::new(Arc::clone(engine)))
    .serve(crate::ops::create_ai_guardrail::CreateAIGuardrail::new(Arc::clone(engine)))
    .serve(crate::ops::create_ai_guardrail_version::CreateAIGuardrailVersion::new(Arc::clone(
        engine,
    )))
    .serve(crate::ops::create_ai_prompt::CreateAIPrompt::new(Arc::clone(engine)))
    .serve(crate::ops::create_ai_prompt_version::CreateAIPromptVersion::new(Arc::clone(engine)))
    .serve(crate::ops::create_assistant::CreateAssistant::new(Arc::clone(engine)))
    .serve(crate::ops::create_assistant_association::CreateAssistantAssociation::new(
        Arc::clone(engine),
    ))
    .serve(crate::ops::create_content_association::CreateContentAssociation::new(Arc::clone(
        engine,
    )))
    .serve(crate::ops::create_knowledge_base::CreateKnowledgeBase::new(Arc::clone(engine)))
    .serve(crate::ops::create_message_template::CreateMessageTemplate::new(Arc::clone(engine)))
    .serve(crate::ops::create_message_template_attachment::CreateMessageTemplateAttachment::new(
        Arc::clone(engine),
    ))
    .serve(crate::ops::create_message_template_version::CreateMessageTemplateVersion::new(
        Arc::clone(engine),
    ))
    .serve(crate::ops::create_quick_response::CreateQuickResponse::new(Arc::clone(engine)))
    .serve(crate::ops::create_session::CreateSession::new(Arc::clone(engine)))
    .serve(crate::ops::deactivate_message_template::DeactivateMessageTemplate::new(Arc::clone(
        engine,
    )))
    .serve(crate::ops::delete_ai_agent::DeleteAIAgent::new(Arc::clone(engine)))
    .serve(crate::ops::delete_ai_agent_version::DeleteAIAgentVersion::new(Arc::clone(engine)))
    .serve(crate::ops::delete_ai_guardrail::DeleteAIGuardrail::new(Arc::clone(engine)))
    .serve(crate::ops::delete_ai_guardrail_version::DeleteAIGuardrailVersion::new(Arc::clone(
        engine,
    )))
    .serve(crate::ops::delete_ai_prompt::DeleteAIPrompt::new(Arc::clone(engine)))
    .serve(crate::ops::delete_ai_prompt_version::DeleteAIPromptVersion::new(Arc::clone(engine)))
    .serve(crate::ops::delete_assistant::DeleteAssistant::new(Arc::clone(engine)))
    .serve(crate::ops::delete_assistant_association::DeleteAssistantAssociation::new(
        Arc::clone(engine),
    ))
    .serve(crate::ops::delete_content_association::DeleteContentAssociation::new(Arc::clone(
        engine,
    )))
    .serve(crate::ops::delete_import_job::DeleteImportJob::new(Arc::clone(engine)))
    .serve(crate::ops::delete_knowledge_base::DeleteKnowledgeBase::new(Arc::clone(engine)))
    .serve(crate::ops::delete_message_template::DeleteMessageTemplate::new(Arc::clone(engine)))
    .serve(crate::ops::delete_message_template_attachment::DeleteMessageTemplateAttachment::new(
        Arc::clone(engine),
    ))
    .serve(crate::ops::delete_quick_response::DeleteQuickResponse::new(Arc::clone(engine)))
    .serve(crate::ops::get_ai_agent::GetAIAgent::new(Arc::clone(engine)))
    .serve(crate::ops::get_ai_guardrail::GetAIGuardrail::new(Arc::clone(engine)))
    .serve(crate::ops::get_ai_prompt::GetAIPrompt::new(Arc::clone(engine)))
    .serve(crate::ops::get_assistant::GetAssistant::new(Arc::clone(engine)))
    .serve(crate::ops::get_assistant_association::GetAssistantAssociation::new(Arc::clone(
        engine,
    )))
    .serve(crate::ops::get_content_association::GetContentAssociation::new(Arc::clone(engine)))
    .serve(crate::ops::get_import_job::GetImportJob::new(Arc::clone(engine)))
    .serve(crate::ops::get_knowledge_base::GetKnowledgeBase::new(Arc::clone(engine)))
    .serve(crate::ops::get_message_template::GetMessageTemplate::new(Arc::clone(engine)))
    .serve(crate::ops::get_next_message::GetNextMessage::new(Arc::clone(engine)))
    .serve(crate::ops::get_quick_response::GetQuickResponse::new(Arc::clone(engine)))
    .serve(crate::ops::get_recommendations::GetRecommendations::new(Arc::clone(engine)))
    .serve(crate::ops::get_session::GetSession::new(Arc::clone(engine)))
    .serve(crate::ops::list_ai_agent_versions::ListAIAgentVersions::new(Arc::clone(engine)))
    .serve(crate::ops::list_ai_agents::ListAIAgents::new(Arc::clone(engine)))
    .serve(crate::ops::list_ai_guardrail_versions::ListAIGuardrailVersions::new(Arc::clone(
        engine,
    )))
    .serve(crate::ops::list_ai_guardrails::ListAIGuardrails::new(Arc::clone(engine)))
    .serve(crate::ops::list_ai_prompt_versions::ListAIPromptVersions::new(Arc::clone(engine)))
    .serve(crate::ops::list_ai_prompts::ListAIPrompts::new(Arc::clone(engine)))
    .serve(crate::ops::list_assistant_associations::ListAssistantAssociations::new(Arc::clone(
        engine,
    )))
    .serve(crate::ops::list_assistants::ListAssistants::new(Arc::clone(engine)))
    .serve(crate::ops::list_content_associations::ListContentAssociations::new(Arc::clone(
        engine,
    )))
    .serve(crate::ops::list_contents::ListContents::new(Arc::clone(engine)))
    .serve(crate::ops::list_import_jobs::ListImportJobs::new(Arc::clone(engine)))
    .serve(crate::ops::list_knowledge_bases::ListKnowledgeBases::new(Arc::clone(engine)))
    .serve(crate::ops::list_message_template_versions::ListMessageTemplateVersions::new(
        Arc::clone(engine),
    ))
    .serve(crate::ops::list_message_templates::ListMessageTemplates::new(Arc::clone(engine)))
    .serve(crate::ops::list_messages::ListMessages::new(Arc::clone(engine)))
    .serve(crate::ops::list_models::ListModels::new(Arc::clone(engine)))
    .serve(crate::ops::list_quick_responses::ListQuickResponses::new(Arc::clone(engine)))
    .serve(crate::ops::list_spans::ListSpans::new(Arc::clone(engine)))
    .serve(crate::ops::list_tags_for_resource::ListTagsForResource::new(Arc::clone(engine)))
    .serve(crate::ops::notify_recommendations_received::NotifyRecommendationsReceived::new(
        Arc::clone(engine),
    ))
    .serve(crate::ops::put_feedback::PutFeedback::new(Arc::clone(engine)))
    .serve(crate::ops::query_assistant::QueryAssistant::new(Arc::clone(engine)))
    .serve(crate::ops::register_assistant_replica_key::RegisterAssistantReplicaKey::new(
        Arc::clone(engine),
    ))
    .serve(crate::ops::register_knowledge_base_replica_key::RegisterKnowledgeBaseReplicaKey::new(
        Arc::clone(engine),
    ))
    .serve(crate::ops::remove_assistant_ai_agent::RemoveAssistantAIAgent::new(Arc::clone(
        engine,
    )))
    .serve(crate::ops::remove_knowledge_base_template_uri::RemoveKnowledgeBaseTemplateUri::new(
        Arc::clone(engine),
    ))
    .serve(crate::ops::render_message_template::RenderMessageTemplate::new(Arc::clone(engine)))
    .serve(crate::ops::search_content::SearchContent::new(Arc::clone(engine)))
    .serve(crate::ops::search_message_templates::SearchMessageTemplates::new(Arc::clone(
        engine,
    )))
    .serve(crate::ops::search_quick_responses::SearchQuickResponses::new(Arc::clone(engine)))
    .serve(crate::ops::search_sessions::SearchSessions::new(Arc::clone(engine)))
    .serve(crate::ops::start_content_upload::StartContentUpload::new(Arc::clone(engine)))
    .serve(crate::ops::tag_resource::TagResource::new(Arc::clone(engine)))
    .serve(crate::ops::untag_resource::UntagResource::new(Arc::clone(engine)))
    .serve(crate::ops::update_ai_agent::UpdateAIAgent::new(Arc::clone(engine)))
    .serve(crate::ops::update_ai_guardrail::UpdateAIGuardrail::new(Arc::clone(engine)))
    .serve(crate::ops::update_ai_prompt::UpdateAIPrompt::new(Arc::clone(engine)))
    .serve(crate::ops::update_assistant_ai_agent::UpdateAssistantAIAgent::new(Arc::clone(
        engine,
    )))
    .serve(crate::ops::update_knowledge_base_template_uri::UpdateKnowledgeBaseTemplateUri::new(
        Arc::clone(engine),
    ))
    .serve(crate::ops::update_message_template::UpdateMessageTemplate::new(Arc::clone(engine)))
    .serve(crate::ops::update_message_template_metadata::UpdateMessageTemplateMetadata::new(
        Arc::clone(engine),
    ))
    .serve(crate::ops::update_quick_response::UpdateQuickResponse::new(Arc::clone(engine)))
    .serve(crate::ops::update_session::UpdateSession::new(Arc::clone(engine)))
    .serve(crate::ops::update_session_data::UpdateSessionData::new(Arc::clone(engine)));
    let mut table = door.finish();
    // The content operations, served in FRONT of the door: the recorded answer to a
    // `CreateContent` with more `metadata` entries than the modelled maximum, and to an
    // `UpdateContent` with such a map or with a `title` past its modelled maximum, is the
    // operation's own modelled `ValidationException` carrying AWS's constraint-violation
    // sentence — which names the member, the requirement and the offending value — rather
    // than the door's fixed sentence.
    serve_quoting(
        &mut table,
        crate::ops::create_content::CreateContent::new(Arc::clone(engine)),
    );

    // The retrieval and the session-message write, served in FRONT of the door: the
    // recorded answer to a `Retrieve` whose `retrievalQuery` is past its `@length` maximum,
    // and to a `SendMessage` whose `type` is outside `MessageType`, is the operation's own
    // modelled `ValidationException` carrying AWS's constraint-violation sentence — which
    // names the member and the requirement, and the value where the model does not mark the
    // member `@sensitive` — rather than the door's fixed sentence.
    serve_modelled(&mut table, crate::ops::retrieve::Retrieve::new(Arc::clone(engine)));
    serve_modelled(
        &mut table,
        crate::ops::send_message::SendMessage::new(Arc::clone(engine)),
    );

    // The one operation whose out-of-set enum refusal is the service's own.
    serve_worded(
        &mut table,
        crate::ops::start_import_job::StartImportJob::new(Arc::clone(engine)),
        length_body,
    );

    // Every content operation whose route carries a `contentId`: the content read, its
    // summary, the delete and the update, each served behind the authorization stage ahead
    // of the layer it was already served through.
    serve_authorized(
        &mut table,
        crate::ops::get_content::GetContent::new(Arc::clone(engine)),
    );
    serve_authorized(
        &mut table,
        crate::ops::get_content_summary::GetContentSummary::new(Arc::clone(engine)),
    );
    serve_authorized(
        &mut table,
        crate::ops::delete_content::DeleteContent::new(Arc::clone(engine)),
    );
    serve_authorized_quoting(
        &mut table,
        crate::ops::update_content::UpdateContent::new(Arc::clone(engine)),
    );
    table
}
