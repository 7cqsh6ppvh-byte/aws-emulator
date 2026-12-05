// SPDX-License-Identifier: CC0-1.0

//! How this service's `restJson1` ERROR document carries a modelled error's `message`
//! member, and the body of the one error class RUM states no sentence for.
//!
//! RULE: every error document CloudWatch RUM answers with CARRIES the error shape's
//! modelled `message` member — the sentence the service states for that class, or, for a
//! class it states none for, the member written with JSON `null` rather than left out — so
//! a client can tell "this class carries no sentence" from "the sentence is the empty
//! string".
//!
//! The framework's generic serializer writes an absent member by writing NOTHING, which is
//! right for a success body — where an absent optional member stays absent, as in every AWS
//! JSON response — but drops the key out of the error document, and an SDK cannot see the
//! difference the rule is about: a JSON error parser substitutes the EMPTY STRING for a
//! `message` key the document does not carry and reports "none" only for a key whose value
//! is `null`. An omitted member therefore reaches every client as "the sentence is empty",
//! which is the opposite of what such a class states.
//!
//! The rule is not this service's alone, so the codec implementing it is the shared
//! [`service_common::error_message_member`]'s and this module only states which codec this
//! service takes: [`MessagePresentRestJson`] is the protocol `service.rs` hands the dispatch
//! sequence through [`smithy_server_runtime::Service::override_protocol`], so EVERY modelled
//! failure of EVERY operation goes out with the member present and no handler or error
//! constructor mentions the rendering at all. Everything else — routing, request
//! deserialization, success bodies, the status, the `__type` discriminator, the
//! `x-amzn-errortype` header and an error whose sentence IS stated — is the framework's own
//! restJson1 protocol, delegated to unchanged. A refusal rendered BEFORE a handler runs (an
//! absent required member, a value outside a modelled bound) is not reached from this seam:
//! the dispatch walk renders it from the protocol's pre-dispatch envelope, and this service
//! words those through `crate::state::validation` instead.
//!
//! WHICH classes state no sentence is each class's own recorded fact, not a property of the
//! rendering: every error shape of this model declares `message` (`smithy_query(query="shape",
//! shape="MalformedPolicyDocumentException,PolicyNotFoundException,ValidationException",
//! model_path="services/service-com-amazonaws-rum-rum/smithy-model/com-amazonaws-rum-rum.json")`),
//! and every refusal this service builds states one — `crate::state::POLICY_NOT_FOUND_MESSAGE`
//! and its neighbours — except [`MalformedPolicyDocument`], whose body is below.

use aws_smithy_schema::serde::{SerdeError, SerializableStruct, ShapeSerializer};

pub use service_common::error_message_member::MessagePresentRestJson;

/// The body RUM answers `MalformedPolicyDocumentException` with: the error CLASS alone, with
/// no sentence of its own.
///
/// Recorded behaviour: a `PutResourcePolicy` whose `PolicyDocument` the policy grammar
/// refuses is answered 400 `MalformedPolicyDocumentException` carrying no message TEXT at
/// all, so which rule of that grammar the document broke
/// (`crate::state::policy_document_refusal`) stays inside the service and no diagnostic of
/// this crate's JSON parser reaches the wire. The modelled member is still on the wire, as
/// the explicit JSON `null` the module rule above writes for a class that states no
/// sentence; this type only declines to state one, and writes no member itself.
///
/// It is the PAYLOAD of `PutResourcePolicy`'s `MalformedPolicyDocumentException` variant
/// (`crate::ops::put_resource_policy`, which imports it under that name, shadowing the
/// generated shape of the same name for that one module): `#[operation_error]` names a
/// variant's payload type after the variant, so an operation chooses this body by importing
/// it. The generated shape `crate::ops::types::MalformedPolicyDocumentException` stays the
/// model's own — it is what carries the schema the member is written against, and what a
/// later refusal of this class WITH a sentence would be built from.
#[derive(Debug, Clone, Copy, Default)]
pub struct MalformedPolicyDocument;

impl MalformedPolicyDocument {
    /// The shape name the error document's `__type` and the `x-amzn-errortype` header carry,
    /// read off the generated shape rather than spelled again here, so the wire code stays
    /// the model's. The generated `OperationError::shape_name` calls this.
    pub const fn shape_name() -> &'static str {
        crate::ops::types::MalformedPolicyDocumentException::shape_name()
    }
}

impl std::fmt::Display for MalformedPolicyDocument {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The class alone, exactly as this body reports it: there is no sentence to append.
        write!(f, "{}", Self::shape_name())
    }
}

impl std::error::Error for MalformedPolicyDocument {}

impl SerializableStruct for MalformedPolicyDocument {
    fn serialize_members(&self, _s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        // No member: this class states no sentence, and the modelled `message` member is
        // written as JSON `null` by the codec this module's rule names.
        Ok(())
    }
}
