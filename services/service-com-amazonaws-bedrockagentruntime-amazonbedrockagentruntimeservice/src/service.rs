// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-bedrockagentruntime-amazonbedrockagentruntimeservice` service: how it claims requests and how it words the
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

use service_common::event_stream::EventStreamRoute;
use smithy_server_runtime::{http, ErasedOperation, Refusal, Refused, Service, Violation};
use std::sync::Arc;

use crate::ops::agentic_retrieve_stream::{self, AgenticRetrieveStream};
use crate::ops::invoke_agent::{self, InvokeAgent};
use crate::ops::invoke_flow::{self, InvokeFlow};
use crate::ops::invoke_inline_agent::{self, InvokeInlineAgent};
use crate::ops::optimize_prompt::{self, OptimizePrompt};
use crate::ops::retrieve_and_generate_stream::{self, RetrieveAndGenerateStream};

/// See the module docs of that file: serves the content of an ingested document at the
/// pre-signed URL `GetDocumentContent` hands out for it, which is not an API call at all.
pub(crate) mod ingested_content;

/// See the module docs of that file: the collection a constraint clause about a COLLECTION
/// member quotes, which [`Service::override_refusal`] cannot state because it is handed the
/// violations alone and never the request they were found in.
pub(crate) mod submitted_collections;

/// The `@pattern` this service PUBLISHES for a member whose on-disk model records a STALE
/// spelling of the same constraint, keyed by the stale text the generated schema carries.
///
/// A refusal states the requirement the SERVICE publishes, and for these members the model
/// shipped in `smithy-model/` and the service disagree: each pair below is one member shape
/// whose recorded refusal quotes an expression the on-disk `@pattern` does not spell, so the
/// published one is what a caller lifting the expression out of the message has to satisfy.
/// Keyed by the MODEL's text rather than by a member path, so a model that is refreshed to
/// the published spelling stops matching here and the override falls away by itself, and so
/// that every member reaching the same shape states one requirement.
///
/// What each pair records, from the recorded refusals of this service:
///
/// * `KnowledgeBaseArn` — the partition alternation names the three ISOLATED partitions
///   beside the commercial, China and GovCloud ones, so a knowledge-base ARN in any
///   partition this service serves satisfies the stated expression;
/// * `KmsKeyArn` — the same partition alternation, on the customer-managed-key ARN both
///   `CreateSession` and the inline-agent invocation accept;
/// * `TaggableResourcesArn` — the published expression admits the two RUNTIME resource
///   kinds this plane's tagging operations address (the session and the prompt-optimisation
///   job) with an identifier of the general ARN resource grammar, where the on-disk
///   spelling names the session alone with a uuid body.
///
/// The CHECK stays the model's: only the expression a refusal QUOTES is decided here.
const PUBLISHED_PATTERNS: &[(&str, &str)] = &[
    (
        "^arn:aws(|-cn|-us-gov):bedrock:[a-zA-Z0-9-]*:[0-9]{12}:knowledge-base/[0-9a-zA-Z]+$",
        "^arn:aws(|-cn|-us-gov|-iso|-iso-b|-iso-f):bedrock:[a-zA-Z0-9-]*:[0-9]{12}\
         :knowledge-base/[0-9a-zA-Z]+$",
    ),
    (
        "^arn:aws(|-cn|-us-gov):kms:[a-zA-Z0-9-]*:[0-9]{12}:key/[a-zA-Z0-9-]{36}$",
        "^arn:aws(|-cn|-us-gov|-iso|-iso-b|-iso-f):kms:[a-zA-Z0-9-]*:[0-9]{12}\
         :key/[a-zA-Z0-9-]{36}$",
    ),
    (
        "(^arn:aws(-[^:]+)?:bedrock:[a-zA-Z0-9-]+:[0-9]{12}:(session)/[a-f0-9]{8}-[a-f0-9]{4}\
         -[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$)",
        "^arn:aws(-[^:]+)?:bedrock:[a-zA-Z0-9-]+:[0-9]{12}\
         :(session|advanced-optimize-prompt-job)/[a-zA-Z0-9-]+$",
    ),
];

/// The expression a `@pattern` refusal of this service QUOTES: the published constraint
/// ([`PUBLISHED_PATTERNS`]) stated as the expression the whole value must match
/// (`service_common::validation::whole_value_expression`).
fn quoted_pattern(modelled: &str) -> String {
    let published = PUBLISHED_PATTERNS
        .iter()
        .find(|(stale, _)| *stale == modelled)
        .map_or(modelled, |(_, published)| *published);
    service_common::validation::whole_value_expression(published)
}

/// The enumerated value sets this service states in an order of its OWN: one row per
/// enumerated type, holding the values as the MODEL declares them and the same values in the
/// order this service's own refusals state them.
///
/// The model half is matched as a SET, so an enum is recognised by the values a member admits
/// and not by the order a schema presents them in: one type is stated alike for every member
/// targeting it, in any operation and at any depth, and a model revision that reordered its
/// own declaration would not move the stated set. A set no row names keeps the order it
/// reached the seam in, which is the order the model declares that type's members in.
const STATED_ENUM_VALUE_SETS: &service_common::validation_message::StatedEnumValueSets<'static> =
    &[(
        // `DocumentOutputFormat`, which the model declares `RAW, EXTRACTED`
        // (`smithy_query(query="shape",shape="DocumentOutputFormat")`) and which this
        // service's own refusals state in ascending order — the values the model declares,
        // reordered and nothing else. The model half is the generated slice, so a model
        // revision that ADDED a value to this enum would no longer match this row (the match
        // is on the whole set) and the refusal would fall back to the order the schema
        // carries, which is the framework's own behaviour rather than a wrong order of this
        // service's.
        crate::ops::types::DOCUMENT_OUTPUT_FORMAT_VALUES,
        &["EXTRACTED", "RAW"],
    )];

/// `refusal` with every enumerated type's value set stated in the order THIS service states
/// that type's values in ([`STATED_ENUM_VALUE_SETS`]); every other violation, and every value
/// set this service pins no order of, travels unchanged.
///
/// Only what goes inside the brackets moves: the envelope, the member path, the echoed value
/// and the requirement's wording all keep coming from the one place that writes them, and the
/// ordering itself is `service_common`'s one statement of it. Applied to the violations as
/// they arrive, so it answers for every enum of this model and every member targeting one,
/// whichever operation carried the value.
fn in_stated_enum_order(refusal: &Refusal) -> Refusal {
    let Refusal::Invalid(violations) = refusal else {
        return refusal.clone();
    };
    Refusal::Invalid(
        violations
            .iter()
            .map(|violation| {
                service_common::validation_message::in_stated_enum_order(
                    violation,
                    STATED_ENUM_VALUE_SETS,
                )
            })
            .collect::<Vec<Violation>>(),
    )
}

/// This service's Smithy model: the one source for which of its members are `@sensitive`,
/// and so for which values a refusal does not echo.
///
/// Embedded from the copy this crate's build script writes out of that file: the model's
/// WIRE FACTS, without the entries nothing here reads.
const MODEL_JSON: &str = include_str!(concat!(
    env!("OUT_DIR"),
    "/com-amazonaws-bedrockagentruntime-amazonbedrockagentruntimeservice.json"
));

/// The members of this model whose value a refusal WITHHOLDS, read off [`MODEL_JSON`]
/// rather than listed here, so the decision cannot drift from the model as the model grows
/// a `@sensitive` member.
///
/// A constraint clause echoes the value it rejected, which is the one place a refusal
/// reports the caller's own input back; a member the model marks `@sensitive` carries a
/// prompt, a conversation or a document the caller sent, so its clause names the member and
/// the requirement and states no value at all.
static WITHHELD_MEMBERS: ::std::sync::LazyLock<service_common::sensitive_members::WithheldMembers> =
    ::std::sync::LazyLock::new(|| {
        service_common::sensitive_members::WithheldMembers::from_model(MODEL_JSON)
    });

/// The member paths of this model whose value a refusal withholds and which the name rule
/// above cannot decide: one member NAME this model marks `@sensitive` in one input and not
/// in another, so the two are told apart by WHERE the clause's path starts.
///
/// `queries` and `sources` of `RerankRequest` are both `@sensitive` — the list and its
/// element each carry the trait (`smithy_query(query="shape",shape="RerankSourcesList")`) —
/// while the `sources` of `ExternalSourcesRetrieveAndGenerateConfiguration`, which is
/// reached at a path of its own, is not. Each entry is a path PREFIX: everything under a
/// sensitive member is part of that member's value.
const WITHHELD_MEMBER_PATHS: &[&str] = &["queries", "sources"];

/// Whether a clause reported at `member_path` states no value: either the model marks every
/// member of that name `@sensitive` ([`WITHHELD_MEMBERS`]), or the path lies at or under one
/// of this model's own sensitive member paths ([`WITHHELD_MEMBER_PATHS`]).
fn withholds_value(member_path: &str) -> bool {
    WITHHELD_MEMBERS.withholds_value(member_path)
        || WITHHELD_MEMBER_PATHS.iter().any(|withheld| {
            member_path == *withheld
                || member_path
                    .strip_prefix(withheld)
                    .is_some_and(|rest| rest.starts_with('.'))
        })
}

/// The `com-amazonaws-bedrockagentruntime-amazonbedrockagentruntimeservice` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
///
/// Besides the generated entry it holds `InvokeInlineAgent` and `OptimizePrompt`. Neither
/// is in the entry's routing table in a servable form: the generated `ErasedOperation` shim
/// of an operation whose output is a `@streaming` union declines the request (it cannot
/// drive `serialize_as_event_stream<P>` through an object-safe `run`), so each is held here
/// behind an [`EventStreamRoute`] and routed by [`EmulatedService::override_operation`] —
/// which the router consults FIRST, before the generated table.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    entry: crate::ServiceDefinition<Eng>,
    agentic_retrieve_stream: EventStreamRoute<AgenticRetrieveStream<Eng>>,
    invoke_agent: EventStreamRoute<InvokeAgent<Eng>>,
    invoke_flow: EventStreamRoute<InvokeFlow<Eng>>,
    invoke_inline_agent: EventStreamRoute<InvokeInlineAgent<Eng>>,
    optimize_prompt: EventStreamRoute<OptimizePrompt<Eng>>,
    retrieve_and_generate_stream: EventStreamRoute<RetrieveAndGenerateStream<Eng>>,
    /// Serves the pre-signed addresses `GetDocumentContent` hands out for the content of a
    /// document whose bytes travelled in its ingestion; [`Service::override_operation`]
    /// hands it the requests it claims (see [`ingested_content`]).
    ingested_content: ingested_content::IngestedContentRoute<Eng>,
    /// The same modelled operations the generated table holds, each served so that a
    /// constraint clause about a COLLECTION member states the collection the request
    /// carried, keyed by the routing key the protocol resolves and built from the SAME
    /// shared engine (see [`submitted_collections`]). Held on the service because
    /// [`Service::override_operation`] hands back a borrow of `self`.
    quoting_submitted_collections: smithy_server_runtime::OperationRoutingTable,
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self {
            entry: crate::ServiceDefinition::new(engine.clone()),
            agentic_retrieve_stream: EventStreamRoute(AgenticRetrieveStream::new(engine.clone())),
            invoke_agent: EventStreamRoute(InvokeAgent::new(engine.clone())),
            invoke_flow: EventStreamRoute(InvokeFlow::new(engine.clone())),
            invoke_inline_agent: EventStreamRoute(InvokeInlineAgent::new(engine.clone())),
            optimize_prompt: EventStreamRoute(OptimizePrompt::new(engine.clone())),
            retrieve_and_generate_stream: EventStreamRoute(RetrieveAndGenerateStream::new(
                engine.clone(),
            )),
            quoting_submitted_collections: submitted_collections::quoting_submitted_collections(
                &engine,
            ),
            ingested_content: ingested_content::IngestedContentRoute::new(engine),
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
        // The content of an ingested document, which is not an API call at all: it is the
        // artifact `GetDocumentContent` hands out a pre-signed URL for, on a path space no
        // Bedrock model publishes (see [`ingested_content`]). Claimed first, because such a
        // request addresses no modelled route for the rule below to recognise — and claimed
        // ONLY as the pre-signed fetch such an address is: the method, the path space and the
        // SigV4 query authentication of a pre-signed request all have to be there
        // ([`ingested_content::claims_content_fetch`]), the framework's own request
        // authentication verifies that signature and its expiry window before any route
        // runs, and the store that minted the address decides which document it may reach.
        // So a request to this path space carrying no pre-signature is claimed by nothing
        // here and no content is served for it.
        if ingested_content::claims_content_fetch(parts) {
            return true;
        }
        // This service signs as `bedrock`, the signing name every Bedrock-family service
        // shares while serving its own endpoint (`bedrock-agent-runtime` here). Claiming
        // on that name alone makes all six claimants for every Bedrock request, which the
        // router answers `500 AmbiguousService` — a code no AWS model carries — rather
        // than serving one of them.
        //
        // So the claim is this model's own path space (`sessions`, `rerank`,
        // `retrieveAndGenerate`, `agenticRetrieveStream`, `generateQuery`,
        // `optimize-prompt`, …), through the one rule `service_common::bedrock` states
        // for the family (which narrows `service_common::claims_request` with the family's
        // shared-segment split). The `agents`, `knowledgebases`, `flows` and `tags`
        // segments are also published by the `bedrock-agent` build-time plane: under the
        // first three the two models bind DIFFERENT routes, so this service claims only
        // the routes its own model binds (`POST /knowledgebases/{id}/retrieve`, the flow
        // execution paths, the agent memory and invocation paths); under `tags` both bind
        // the identical three routes and the ARN in the path names the plane that MINTS the
        // tagged resource — each model enumerates the resource types its OWN tagging
        // admits and the two enumerations are disjoint — so this service claims a request
        // naming a resource IT mints (a session, an advanced-optimize-prompt job), and an
        // ARN naming no taggable resource of either plane, which neither can resolve, as
        // the segment's declared owner. `None` for the RPC argument: every operation here
        // is bound to a URI.
        service_common::bedrock::claims_request(
            parts,
            self.definition(),
            crate::ROUTE_PATH_SEGMENTS,
            None,
        )
    }

    fn override_operation(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<&dyn ErasedOperation> {
        // `InvokeInlineAgent` and `OptimizePrompt`, which the generated routing table
        // cannot serve: each one's output is a `@streaming` union, so the generated shim
        // declines the request. Each is routed by the one route the operation itself
        // recognises (`<operation>::addresses`), so nothing else is touched — every other
        // request resolves through the generated table.
        if agentic_retrieve_stream::addresses(req) {
            return Some(&self.agentic_retrieve_stream);
        }
        if invoke_agent::addresses(req) {
            return Some(&self.invoke_agent);
        }
        if invoke_flow::addresses(req) {
            return Some(&self.invoke_flow);
        }
        if invoke_inline_agent::addresses(req) {
            return Some(&self.invoke_inline_agent);
        }
        if optimize_prompt::addresses(req) {
            return Some(&self.optimize_prompt);
        }
        if retrieve_and_generate_stream::addresses(req) {
            return Some(&self.retrieve_and_generate_stream);
        }
        // The fetch of a document's content, which the generated table cannot serve either:
        // the model binds no operation to its path space at all. Routed only for a PRE-SIGNED
        // `GET` whose address parses — the same test `can_handle` claimed it by — after the
        // framework has verified that signature and its expiry window; the authenticator the
        // address carries is then checked by the store that minted it, so neither this seam
        // nor the route decides on its own that a request may read a document.
        if self.ingested_content.claims(req).is_some() {
            return Some(&self.ingested_content as &dyn ErasedOperation);
        }
        // Every other request is served by the operation the generated routing table names,
        // through the layer that lets a constraint clause about a COLLECTION member state
        // the collection the request carried (see [`submitted_collections`]). The routing
        // DECISION is not overridden: the key is resolved by the model's own protocol, and a
        // request that table cannot serve is declined here, so the framework's
        // routing-error path stays exactly as it was.
        let operation = self.definition().protocol().routing_key(req).ok()?;
        self.definition().routing_table().get(operation)?;
        self.quoting_submitted_collections.get(operation)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent
        // required member, or a value outside a declared bound) to let this
        // service reword it. Returning `None` keeps the framework's default
        // wording. To state a refusal the way the emulated service states it,
        // replace this body with a `match refusal { .. }` that returns
        // `Some(Refused { code, message })` for the cases you reword and `None`
        // for the rest. Replace BOTH the code and the message: a client branches
        // on the code, so a message without its matching code is worse than
        // leaving both alone.
        //
        // This service restates a `@pattern` failure as the expression the WHOLE VALUE has
        // to match: the `^`/`$` a model writes to demand a whole-string match are not part
        // of the expression a value satisfies, and an end the model leaves OPEN is spelled
        // with the unconstrained run it admits, so a caller that compiles or compares the
        // quoted expression gets one its own whole value has to satisfy. Of the renderings
        // the shared home offers this service states
        // `service_common::validation::whole_value_expression`, which decides the two ends
        // independently and keeps a leftover top-level alternation grouped.
        //
        // The expression it is applied to is the constraint this service PUBLISHES
        // (`PUBLISHED_PATTERNS`), which for three member shapes is not the stale spelling the
        // on-disk model carries.
        //
        // It also states an enumerated type's value SET in the order this service lists that
        // type ([`in_stated_enum_order`]) rather than the order the schema presents it in,
        // and states NO VALUE for a clause about a member the model marks `@sensitive`
        // ([`withholds_value`]), which the runtime schemas do not carry.
        //
        // Those are the ONLY things decided here: which refusals are restated, the modelled
        // `ValidationException` code, the envelope, the member paths and every other
        // requirement are the shared
        // `service_common::validation_message::aws_validation_refusal_withholding_with`'s
        // and the framework's, so this service cannot drift from them. Every other violation
        // class keeps the framework's wording, and an authentication refusal keeps it too:
        // it is not an input-constraint failure.
        service_common::validation_message::aws_validation_refusal_withholding_with(
            &in_stated_enum_order(refusal),
            quoted_pattern,
            withholds_value,
        )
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
