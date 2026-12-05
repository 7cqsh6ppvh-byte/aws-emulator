// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-comprehend-comprehend-20171127` service: how it claims requests and how it words the
//! failures the framework hands back.
//!
//! EDIT THIS FILE. It is emitted once with working defaults and is never
//! regenerated, so a choice made here survives adding another service or
//! re-running the generator.
//!
//! `EmulatedService` is what the router mounts (`EmulatedService::new(engine)`).
//! It wraps the generated [`ServiceDefinition`], which carries the model-derived half
//! of this service — its identity, its wire protocol, and its operation routing
//! table — built from the Smithy model at compile time. You do not edit the
//! entry; you edit the behavioral seams below.
//!
//! Five opt-in seams are yours to change; every one defaults to the framework's
//! own behaviour, so an unedited service still routes and answers correctly:
//!
//! - `can_handle` — which requests this service claims. The default matches the
//!   request's resolved route key against this service's signing name. Edit it
//!   for anything the model does not express: a signing name shared by several
//!   services, or routing that keys on the access-key id.
//! - `override_operation` — serve a request the model's routing key cannot name
//!   correctly. The default returns `None`, so every request resolves through the
//!   generated routing table. Return `Some(op)` to route one yourself.
//! - `override_refusal` — how this service words a request the framework refused
//!   before any handler ran. The default returns `None`, keeping the framework's
//!   wording. See the inline note on that method for how to reword.
//! - `override_routing_error` — how this service words a request that reached it
//!   but named no modeled operation. The default returns `None`, so the entry
//!   renders the protocol-correct default (query -> 400 InvalidAction, awsJson ->
//!   404, …). Return `Some(resp)` to answer in your own envelope if desired.
//! - `override_framework_error` — how this service words a transport-level
//!   failure the orchestrator detects up front (e.g. a malformed `aws-chunked`
//!   body). The default returns `None`, keeping the entry's protocol-correct
//!   rendering. Return `Some(resp)` to reword it if desired.
//!
//! The model-derived half of this service — its identity, wire protocol, routing
//! table, and the default error renderers — lives in the generated `ServiceDefinition`
//! and is reached, not edited, through the one `definition` method below. You
//! do not write it; editing the entry would let this file drift from the model.

use ::aws_smithy_schema::Schema;
use ::service_common::validation::{list_of_element, unanchored};
use ::service_common::validation_message::{
    element_constraint_set, element_set_requirement, envelope_over, in_hashed_enum_order,
    requirement, valueless_clause,
};
use smithy_server_runtime::{
    http, ErasedOperation, Refusal, Refused, Service, Violation, ViolationKind,
};
use std::collections::HashSet;
use std::sync::Arc;

/// How this service refuses submitted text that has no UTF-8 encoding: the one question
/// that has to be asked of a request BEFORE the framework's walk begins, because the
/// shared JSON string decoder cannot read such a body into an input at all.
mod text_encoding;

/// The error code this service answers an input-constraint violation with — the
/// same code (and HTTP 400) the framework would otherwise have named, restated
/// here because `override_refusal` replaces the code and the message together.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// Every shape of this model a clause's element constraint set may be declared by: all
/// of its operation INPUT shapes, and the structures those inputs NEST that declare a
/// collection member, as the generated schema statics.
///
/// Both groups are needed because codegen attaches a collection member's element
/// constraints to THAT member's own schema: for a top-level member that schema lives on
/// the operation input, and for a member of a nested structure on the structure's own, so
/// a clause stated at `inputDataConfig.augmentedManifests.1.member.attributeNames` finds
/// its set here. One list rather than two, so a member several shapes declare is resolved
/// over all of them at once: they have to AGREE on the element set or the lookup answers
/// nothing ([`element_constraint_set`]), which leaves the clause the framework's own
/// rather than letting one group's reading win silently.
///
/// Regenerate the input half with `grep -h 'const INPUT_SCHEMA' src/ops/*.rs`, which names
/// exactly those statics; the nested half is every structure the model nests under an
/// input that declares a list or map member of its own
/// (`smithy_query(query="shape",shape="…")` names the collection on each). A shape missing
/// from the list leaves the clause the framework's own, at the path its walk built.
const DECLARING_SHAPES: &[&Schema] = {
    use crate::ops::types as t;
    &[
        t::BATCH_DETECT_DOMINANT_LANGUAGE_INPUT_SCHEMA,
        t::BATCH_DETECT_ENTITIES_INPUT_SCHEMA,
        t::BATCH_DETECT_KEY_PHRASES_INPUT_SCHEMA,
        t::BATCH_DETECT_SENTIMENT_INPUT_SCHEMA,
        t::BATCH_DETECT_SYNTAX_INPUT_SCHEMA,
        t::BATCH_DETECT_TARGETED_SENTIMENT_INPUT_SCHEMA,
        t::CLASSIFY_DOCUMENT_INPUT_SCHEMA,
        t::CONTAINS_PII_ENTITIES_INPUT_SCHEMA,
        t::CREATE_DATASET_INPUT_SCHEMA,
        t::CREATE_DOCUMENT_CLASSIFIER_INPUT_SCHEMA,
        t::CREATE_ENDPOINT_INPUT_SCHEMA,
        t::CREATE_ENTITY_RECOGNIZER_INPUT_SCHEMA,
        t::CREATE_FLYWHEEL_INPUT_SCHEMA,
        t::DELETE_DOCUMENT_CLASSIFIER_INPUT_SCHEMA,
        t::DELETE_ENDPOINT_INPUT_SCHEMA,
        t::DELETE_ENTITY_RECOGNIZER_INPUT_SCHEMA,
        t::DELETE_FLYWHEEL_INPUT_SCHEMA,
        t::DELETE_RESOURCE_POLICY_INPUT_SCHEMA,
        t::DESCRIBE_DATASET_INPUT_SCHEMA,
        t::DESCRIBE_DOCUMENT_CLASSIFICATION_JOB_INPUT_SCHEMA,
        t::DESCRIBE_DOCUMENT_CLASSIFIER_INPUT_SCHEMA,
        t::DESCRIBE_DOMINANT_LANGUAGE_DETECTION_JOB_INPUT_SCHEMA,
        t::DESCRIBE_ENDPOINT_INPUT_SCHEMA,
        t::DESCRIBE_ENTITIES_DETECTION_JOB_INPUT_SCHEMA,
        t::DESCRIBE_ENTITY_RECOGNIZER_INPUT_SCHEMA,
        t::DESCRIBE_EVENTS_DETECTION_JOB_INPUT_SCHEMA,
        t::DESCRIBE_FLYWHEEL_INPUT_SCHEMA,
        t::DESCRIBE_FLYWHEEL_ITERATION_INPUT_SCHEMA,
        t::DESCRIBE_KEY_PHRASES_DETECTION_JOB_INPUT_SCHEMA,
        t::DESCRIBE_PII_ENTITIES_DETECTION_JOB_INPUT_SCHEMA,
        t::DESCRIBE_RESOURCE_POLICY_INPUT_SCHEMA,
        t::DESCRIBE_SENTIMENT_DETECTION_JOB_INPUT_SCHEMA,
        t::DESCRIBE_TARGETED_SENTIMENT_DETECTION_JOB_INPUT_SCHEMA,
        t::DESCRIBE_TOPICS_DETECTION_JOB_INPUT_SCHEMA,
        t::DETECT_DOMINANT_LANGUAGE_INPUT_SCHEMA,
        t::DETECT_ENTITIES_INPUT_SCHEMA,
        t::DETECT_KEY_PHRASES_INPUT_SCHEMA,
        t::DETECT_PII_ENTITIES_INPUT_SCHEMA,
        t::DETECT_SENTIMENT_INPUT_SCHEMA,
        t::DETECT_SYNTAX_INPUT_SCHEMA,
        t::DETECT_TARGETED_SENTIMENT_INPUT_SCHEMA,
        t::DETECT_TOXIC_CONTENT_INPUT_SCHEMA,
        t::IMPORT_MODEL_INPUT_SCHEMA,
        t::LIST_DATASETS_INPUT_SCHEMA,
        t::LIST_DOCUMENT_CLASSIFICATION_JOBS_INPUT_SCHEMA,
        t::LIST_DOCUMENT_CLASSIFIERS_INPUT_SCHEMA,
        t::LIST_DOCUMENT_CLASSIFIER_SUMMARIES_INPUT_SCHEMA,
        t::LIST_DOMINANT_LANGUAGE_DETECTION_JOBS_INPUT_SCHEMA,
        t::LIST_ENDPOINTS_INPUT_SCHEMA,
        t::LIST_ENTITIES_DETECTION_JOBS_INPUT_SCHEMA,
        t::LIST_ENTITY_RECOGNIZERS_INPUT_SCHEMA,
        t::LIST_ENTITY_RECOGNIZER_SUMMARIES_INPUT_SCHEMA,
        t::LIST_EVENTS_DETECTION_JOBS_INPUT_SCHEMA,
        t::LIST_FLYWHEELS_INPUT_SCHEMA,
        t::LIST_FLYWHEEL_ITERATION_HISTORY_INPUT_SCHEMA,
        t::LIST_KEY_PHRASES_DETECTION_JOBS_INPUT_SCHEMA,
        t::LIST_PII_ENTITIES_DETECTION_JOBS_INPUT_SCHEMA,
        t::LIST_SENTIMENT_DETECTION_JOBS_INPUT_SCHEMA,
        t::LIST_TAGS_FOR_RESOURCE_INPUT_SCHEMA,
        t::LIST_TARGETED_SENTIMENT_DETECTION_JOBS_INPUT_SCHEMA,
        t::LIST_TOPICS_DETECTION_JOBS_INPUT_SCHEMA,
        t::PUT_RESOURCE_POLICY_INPUT_SCHEMA,
        t::START_DOCUMENT_CLASSIFICATION_JOB_INPUT_SCHEMA,
        t::START_DOMINANT_LANGUAGE_DETECTION_JOB_INPUT_SCHEMA,
        t::START_ENTITIES_DETECTION_JOB_INPUT_SCHEMA,
        t::START_EVENTS_DETECTION_JOB_INPUT_SCHEMA,
        t::START_FLYWHEEL_ITERATION_INPUT_SCHEMA,
        t::START_KEY_PHRASES_DETECTION_JOB_INPUT_SCHEMA,
        t::START_PII_ENTITIES_DETECTION_JOB_INPUT_SCHEMA,
        t::START_SENTIMENT_DETECTION_JOB_INPUT_SCHEMA,
        t::START_TARGETED_SENTIMENT_DETECTION_JOB_INPUT_SCHEMA,
        t::START_TOPICS_DETECTION_JOB_INPUT_SCHEMA,
        t::STOP_DOMINANT_LANGUAGE_DETECTION_JOB_INPUT_SCHEMA,
        t::STOP_ENTITIES_DETECTION_JOB_INPUT_SCHEMA,
        t::STOP_EVENTS_DETECTION_JOB_INPUT_SCHEMA,
        t::STOP_KEY_PHRASES_DETECTION_JOB_INPUT_SCHEMA,
        t::STOP_PII_ENTITIES_DETECTION_JOB_INPUT_SCHEMA,
        t::STOP_SENTIMENT_DETECTION_JOB_INPUT_SCHEMA,
        t::STOP_TARGETED_SENTIMENT_DETECTION_JOB_INPUT_SCHEMA,
        t::STOP_TRAINING_DOCUMENT_CLASSIFIER_INPUT_SCHEMA,
        t::STOP_TRAINING_ENTITY_RECOGNIZER_INPUT_SCHEMA,
        t::TAG_RESOURCE_INPUT_SCHEMA,
        t::UNTAG_RESOURCE_INPUT_SCHEMA,
        t::UPDATE_ENDPOINT_INPUT_SCHEMA,
        t::UPDATE_FLYWHEEL_INPUT_SCHEMA,
        // The structures those inputs nest that declare a collection member, each named
        // beside the collection it declares:
        //
        // the augmented manifest a classifier's or recognizer's training data names, and
        // the dataset-side one, whose `AttributeNames` is a list of constrained strings;
        t::AUGMENTED_MANIFESTS_LIST_ITEM_SCHEMA,
        t::DATASET_AUGMENTED_MANIFESTS_LIST_ITEM_SCHEMA,
        // the input data configurations that carry `AugmentedManifests`, and the entity
        // types a recognizer is trained on;
        t::DATASET_INPUT_DATA_CONFIG_SCHEMA,
        t::DOCUMENT_CLASSIFIER_INPUT_DATA_CONFIG_SCHEMA,
        t::ENTITY_RECOGNIZER_INPUT_DATA_CONFIG_SCHEMA,
        t::ENTITY_RECOGNITION_CONFIG_SCHEMA,
        // the labels a flywheel's classification task names;
        t::DOCUMENT_CLASSIFICATION_CONFIG_SCHEMA,
        // the private VPC a training or analysis job runs in: lists of subnet and security
        // group ids;
        t::VPC_CONFIG_SCHEMA,
        // the Textract features a document reader applies;
        t::DOCUMENT_READER_CONFIG_SCHEMA,
        // and the PII entity types a redaction configuration names.
        t::REDACTION_CONFIG_SCHEMA,
    ]
};

/// One violated constraint as this service RENDERS it: a `@pattern` quoted without the
/// whole-value anchors the model wraps the expression in, an enumerated type's value set
/// in the order the layer in front of this service lists one, and every other class
/// exactly as the framework renders it.
///
/// Both renderings are the tree's own ([`unanchored`], [`in_hashed_enum_order`]) and
/// neither reads anything but the model: the value set's order is DERIVED from the
/// declared values themselves, so it belongs to the enumerated type rather than to a
/// member, an operation or a depth, and a type the model gains needs nothing added here.
/// Only WHICH of the renderings this service states is its own. The CHECK always ran the
/// model's pattern as written: this is the quoting alone.
fn as_rendered(violation: &Violation) -> Violation {
    let stated = in_hashed_enum_order(violation);
    match &stated.kind {
        ViolationKind::Pattern(expression) => Violation {
            kind: ViolationKind::Pattern(unanchored(expression)),
            ..stated
        },
        _ => stated,
    }
}

/// The clause this service states at `member` for `requirement_text`.
///
/// The SUBJECT — the frame around the member path, and the separator before the
/// requirement — is read back off the framework's own valueless clause for that member
/// ([`valueless_clause`], over a placeholder whose requirement [`requirement`] states),
/// so no word of the sentence is spelled here and a clause this service assembles cannot
/// drift from one the framework wrote.
fn stated_clause(member: &str, requirement_text: &str) -> Option<String> {
    let placeholder = Violation {
        path: member.to_string(),
        // Any class frames the clause: only the subject, before the requirement, is
        // read back out of it.
        kind: ViolationKind::MissingRequiredMember,
        value: None,
        sensitive: false,
    };
    let framed = valueless_clause(&placeholder)?;
    let subject = framed.strip_suffix(&requirement(ViolationKind::MissingRequiredMember))?;
    Some(format!("{subject}{requirement_text}"))
}

/// The clause a constraint broken by one of a collection's ELEMENTS is stated as — at
/// the COLLECTION member, with the element shape's whole declared constraint set nested
/// inside `Member must satisfy constraint: [ … ]` — or `None` for a violation that is
/// not a collection element's, and for a collection whose element set this model does
/// not answer for.
///
/// The framework reports such a violation at the element it found it on
/// (`<collection>.<1-based position>.member`, naming only the constraint that element
/// broke); this service reports it at the collection, because the member the caller
/// submitted is the collection — so one collection is ONE validation error however many
/// of its elements offend, and which element offended leaves no trace in the sentence.
/// The nested set is everything an element has to satisfy rather than the one bound that
/// happened to fail, which is why it is read off the MODEL ([`element_constraint_set`]
/// over [`DECLARING_SHAPES`]) and not off the violation, and the wrapper around it is the
/// tree's own ([`element_set_requirement`]).
fn element_clause(violation: &Violation) -> Option<String> {
    let collection = list_of_element(&violation.path)?;
    // The member the model constrained is the path's last segment, declared by the shape
    // that nests it.
    let member = collection.rsplit('.').next()?;
    let declared = element_constraint_set(DECLARING_SHAPES, member)?;
    let requirements: Vec<String> = declared
        .into_iter()
        .map(|kind| {
            requirement(
                as_rendered(&Violation {
                    path: collection.to_string(),
                    kind,
                    value: None,
                    sensitive: false,
                })
                .kind,
            )
        })
        .collect();
    stated_clause(collection, &element_set_requirement(&requirements))
}

/// One clause for one violated member.
///
/// The clause states the MEMBER and the REQUIREMENT and interpolates no value the
/// request carried, whichever constraint class failed ([`valueless_clause`]). An absent
/// member is the one class that states a value, `null`, because that is the condition
/// itself rather than something the request sent, so its clause stays the framework's
/// whole sentence. A constraint broken on a collection's ELEMENT is stated at the
/// collection ([`element_clause`]).
fn violation_clause(violation: &Violation) -> String {
    if let Some(grouped) = element_clause(violation) {
        return grouped;
    }
    let stated = as_rendered(violation);
    if matches!(stated.kind, ViolationKind::MissingRequiredMember) {
        return stated.message();
    }
    // A clause the framework already wrote without a value half — a `@sensitive` member's
    // — is already what this service states.
    valueless_clause(&stated).unwrap_or_else(|| stated.message())
}

/// The `ValidationException` message for a framework refusal: the framework's own
/// `<N> validation error(s) detected: ` envelope ([`envelope_over`]) around the clauses
/// this service states, with an identical clause stated once — two offending elements of
/// one collection are one validation error about that member.
///
/// `None` when there is nothing to state, which keeps the framework's own answer.
fn validation_envelope(violations: &[Violation]) -> Option<String> {
    let mut clauses: Vec<String> = Vec::new();
    // Recognised through a set rather than by rescanning what is already collected, as the
    // shared grouped renderer does, so the cost stays linear in the clause count.
    let mut stated: HashSet<String> = HashSet::new();
    for violation in violations {
        let clause = violation_clause(violation);
        if stated.insert(clause.clone()) {
            clauses.push(clause);
        }
    }
    envelope_over(&clauses)
}

/// The `com-amazonaws-comprehend-comprehend-20171127` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    entry: crate::ServiceDefinition<Eng>,
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self {
            entry: crate::ServiceDefinition::new(engine),
        }
    }
}

impl<Eng: Send + Sync + 'static> Service for EmulatedService<Eng> {
    fn definition(&self) -> &dyn smithy_server_runtime::ErasedServiceDefinition {
        // The model-derived half of this service — identity, protocol, routing
        // table, and the default error renderers — lives in the generated entry.
        // The router reads it through this one accessor. Do not edit the entry.
        &self.entry
    }

    fn can_handle(&self, parts: &http::request::Parts) -> bool {
        // Claim a request whose resolved route key is this service's signing
        // name. Edit this for anything the model does not express — a signing
        // name shared by several services, or access-key-id-based routing.
        match smithy_server_runtime::resolve_route_key(parts) {
            Some(key) => key == self.entry.identity().signing_name(),
            None => false,
        }
    }

    fn override_operation(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<&dyn ErasedOperation> {
        // Return `Some(op)` to serve a request the model's routing key cannot name
        // correctly; `None` (the default) lets the generated routing table resolve
        // it. `req` is the whole request, so a decision that depends on the body —
        // the `Action` form field on a query protocol, say — is reachable here.
        //
        // The ONE request this service claims here is one whose body carries text that
        // has no UTF-8 encoding: a `\uXXXX` escape of a UTF-16 surrogate outside a pair,
        // which the shared JSON string decoder cannot read into an input at all, so the
        // walk would answer it as a codec failure in an error class this model does not
        // declare, quoting a fragment of a `@sensitive` document. That is this service's
        // own modelled `InvalidRequestException` (see [`text_encoding`]). Every other
        // request resolves through the generated routing table, untouched.
        text_encoding::refuses(self.definition(), req)
            .then_some(&text_encoding::UNENCODABLE_TEXT as &dyn ErasedOperation)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent
        // required member, or a value outside a declared bound) to let this
        // service reword it.
        //
        // Comprehend words such a refusal as a `ValidationException` (HTTP 400 —
        // the status and code the framework would also have answered, so only the
        // wording changes). The differences from the framework's own rendering are
        // that no clause states the value the request carried, that a constraint
        // broken on an element of a collection is reported on the collection member
        // with the element's requirement nested, and how a `@pattern` and an
        // enumerated value set are rendered; see [`violation_clause`]. An
        // authentication refusal keeps the framework's wording: it is not an
        // input-constraint failure.
        match refusal {
            Refusal::Invalid(violations) => Some(Refused {
                code: VALIDATION_EXCEPTION.to_string(),
                message: validation_envelope(violations)?,
            }),
            _ => None,
        }
    }

    fn override_routing_error(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<aws_smithy_runtime_api::http::Response> {
        // The router calls this when a request reached this service but named no
        // modeled operation — neither `override_operation` nor the generated
        // routing table resolved it. Returning `None` renders the protocol-correct
        // default for this service's envelope (query -> 400 InvalidAction text/xml,
        // awsJson -> 404, rpcv2Cbor -> 404, rest -> 501). Return `Some(resp)` to
        // word that routing failure in your own envelope instead.
        let _ = req;
        None
    }

    fn override_framework_error(
        &self,
        error: &aws_smithy_schema_server::ProtocolError,
    ) -> Option<aws_smithy_runtime_api::http::Response> {
        // The router calls this on a transport-level failure it detects up front —
        // before (or instead of) naming an operation — such as a malformed
        // `aws-chunked` body. Returning `None` keeps the entry's protocol-correct
        // rendering. Return `Some(resp)` to reword that failure in your own
        // envelope. The error is borrowed, so the default renderer can still
        // consume it on `None`.
        let _ = error;
        None
    }
}
