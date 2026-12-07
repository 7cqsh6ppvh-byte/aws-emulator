// SPDX-License-Identifier: CC0-1.0

//! Where a deployment strategy is saved BESIDE AppConfig: the Systems Manager document a
//! strategy whose `ReplicateTo` asks for one is mirrored by, and the two calls that own it.
//!
//! `ReplicateTo` is "save the deployment strategy to a Systems Manager (SSM) document"
//! (`CreateDeploymentStrategyRequest$ReplicateTo`), so a strategy created with
//! [`REPLICATE_TO_SSM_DOCUMENT`] exists in two places: AppConfig's own record of it, and a
//! document of the Systems Manager type reserved for exactly this
//! ([`STRATEGY_DOCUMENT_TYPE`]), named after the strategy. The document is SYSTEMS
//! MANAGER'S resource, not a second copy kept here: it is written and removed through that
//! service's own `CreateDocument` and `DeleteDocument` over the in-process callback
//! ([`::service_common::ssm_client`]), so a client reads the mirror where its owner reports
//! it, the document-name space is one namespace for every owner of a name in it, and the
//! quotas, status clock and refusals of a document are that service's own.
//!
//! What that makes true of the two AppConfig calls:
//!
//! * `CreateDeploymentStrategy` writes the document BEFORE it stores the strategy, so a
//!   name Systems Manager will not give out refuses the call with nothing left behind —
//!   which is the point of taking the name there rather than assuming it is free.
//! * `DeleteDeploymentStrategy` removes the document with the strategy, so the name is free
//!   again for whoever asks for it next.
//!
//! Because the document is that service's resource, a refusal of either hop is that
//! service's answer rather than something AppConfig decides: it is RELAYED, not re-worded.
//! The caller reads the answering service's own sentence verbatim, followed by the clause the
//! SDK layer that relayed the call states around a failed call — which service answered, with
//! what HTTP status, under which error code and for which request ([`relayed_refusal`]). That
//! clause is the workspace's ONE rendering of it
//! ([`::service_common::relayed_refusal::caught_exception_message`]), so a client branching on
//! the relayed code — the taken document name it renames for, the throttle it retries — reads
//! one form whichever emulated service relayed the call.
//!
//! An assembly of this emulator that mounts no Systems Manager at all has no document
//! namespace for either call to reach: the hop is answered by the router rather than by that
//! service ([`TRANSPORT_REFUSALS`]), which refuses no name and reports no document, so
//! neither call is refused for it.

use ::aws_smithy_types::error::metadata::ProvideErrorMetadata;
use ::service_common::query_error_envelope::new_request_id;
use ::service_common::relayed_refusal::{answered_request_id, caught_exception_message, CaughtCall};
use smithy_server_runtime::EmbeddedEmulator;

use super::DeploymentStrategy;

/// The `ReplicateTo` value asking for the strategy to ALSO be saved as a Systems Manager
/// document, from `REPLICATE_TO_VALUES` in `crate::ops::types`; its sibling is
/// [`super::REPLICATE_TO_NONE`], which replicates nowhere.
pub const REPLICATE_TO_SSM_DOCUMENT: &str = "SSM_DOCUMENT";

/// The Systems Manager `DocumentType` a replicated deployment strategy is saved as: "the
/// DeploymentStrategy document type is an internal-use-only document type reserved for
/// AppConfig" (`CreateDocumentRequest$DocumentType`, a value of that service's
/// `DocumentType` enum).
pub const STRATEGY_DOCUMENT_TYPE: &str = "DeploymentStrategy";

/// The `DocumentFormat` the mirror's body is written in: the body below is a JSON object,
/// and `JSON` is the format Systems Manager documents that by ("JSON is the default
/// format", `CreateDocumentRequest$DocumentFormat`) — stated rather than left to the
/// default, because the body's format is not a thing to leave implied.
const DOCUMENT_FORMAT_JSON: &str = "JSON";

/// The error code Systems Manager refuses a call naming a document it does not hold with
/// (`InvalidDocument`, "the specified SSM document doesn't exist"), which for a REMOVAL
/// means the mirror is already gone.
const DOCUMENT_ABSENT_CODE: &str = "InvalidDocument";

/// The codes the in-process transport answers when NO Systems Manager is mounted beside
/// AppConfig, or when more than one service claims its requests. Either way the call reached
/// no Systems Manager: there is no document namespace in this assembly of the emulator to
/// take a name out of, so such an answer says nothing about the name and refuses nothing —
/// the same reading every other service in this workspace gives a routing answer.
const TRANSPORT_REFUSALS: [&str; 2] = ["UnknownService", "AmbiguousService"];

/// What a refusal states when the service that answered it stated no code of its own — a
/// transport-level failure of the in-process hop, which carries no service error at all.
const UNSTATED_CODE: &str = "unstated";

/// Systems Manager's name as the SDK layer that relayed the call reports it, which is
/// neither that service's `sdkId` (`SSM`) nor its endpoint prefix: it is the name the
/// exception classes of that service's own SDK carry, and so the one a relayed refusal
/// attributes the failure to.
const DOCUMENT_SERVICE: &str = "AWSSimpleSystemsManagement";

/// The status a relayed refusal states when the answer carried none to read — a hop that
/// failed before any response came back. Every refusal AppConfig relays about a document
/// NAME is a client error, and `BadRequestException`, the class it relays one inside, is
/// itself an HTTP 400.
const UNSTATED_STATUS: u16 = 400;

/// The `schemaVersion` the body of a replicated deployment strategy declares.
///
/// RECORDED BEHAVIOUR: the document a strategy is replicated to carries
/// `{"schemaVersion": "1.0", "deploymentDurationInMinutes": …, "growthType": …,
/// "growthFactor": …, "finalBakeTimeInMinutes": …}` — the strategy's rollout criteria
/// under the lower-camel-case names this service's own wire members carry, and nothing
/// else: no id, no name (the document's name IS the strategy's), and no `replicateTo` (the
/// document is what the replication produced).
const DOCUMENT_SCHEMA_VERSION: &str = "1.0";

/// Whether a strategy carrying this `ReplicateTo` is mirrored by a Systems Manager
/// document.
#[must_use]
pub fn replicates_to_document(replicate_to: &str) -> bool {
    replicate_to == REPLICATE_TO_SSM_DOCUMENT
}

/// The body of the document that mirrors `strategy`: the strategy's rollout criteria, in
/// the shape [`DOCUMENT_SCHEMA_VERSION`] documents.
///
/// Every criterion is read off the STORED strategy, so the mirror reports the same rollout
/// as `GetDeploymentStrategy` does and nothing a reader of the strategy would not see. A
/// description the strategy does not carry is absent from the body rather than written as
/// an empty one, the same way the strategy's own readers leave the member out.
#[must_use]
pub fn document_body(strategy: &DeploymentStrategy) -> String {
    let mut body = ::serde_json::Map::new();
    body.insert(
        "schemaVersion".to_string(),
        ::serde_json::Value::from(DOCUMENT_SCHEMA_VERSION),
    );
    if let Some(description) = &strategy.description {
        body.insert(
            "description".to_string(),
            ::serde_json::Value::from(description.clone()),
        );
    }
    body.insert(
        "deploymentDurationInMinutes".to_string(),
        ::serde_json::Value::from(strategy.deployment_duration_in_minutes),
    );
    body.insert(
        "growthType".to_string(),
        ::serde_json::Value::from(strategy.growth_type.clone()),
    );
    body.insert(
        "growthFactor".to_string(),
        ::serde_json::Value::from(strategy.growth_factor),
    );
    body.insert(
        "finalBakeTimeInMinutes".to_string(),
        ::serde_json::Value::from(strategy.final_bake_time_in_minutes),
    );
    ::serde_json::Value::Object(body).to_string()
}

/// Write the document that mirrors `strategy`, in the Region the AppConfig call was made
/// in — the Region a Systems Manager document lives in, and so the one the mirror of a
/// strategy created there belongs in.
///
/// Answers `Err` with the refusal AppConfig states for the write when the document was NOT
/// written: the answering service's OWN sentence inside the clause naming the call it came
/// from ([`relayed_refusal`]) — the name that service already holds, a name it does not
/// accept, its document quota. Nothing is written here, so a caller that relays this refusal
/// has created neither the document nor the strategy.
pub async fn write(
    callback: &EmbeddedEmulator,
    region: &str,
    strategy: &DeploymentStrategy,
) -> Result<(), String> {
    let answered = ::service_common::ssm_client::ssm_client(callback, region)
        .create_document()
        .name(strategy.name.clone())
        .document_type(STRATEGY_DOCUMENT_TYPE.into())
        .document_format(DOCUMENT_FORMAT_JSON.into())
        .content(document_body(strategy))
        .send()
        .await;
    match answered {
        Ok(_) => Ok(()),
        Err(error) if reached_no_service(&error) => Ok(()),
        Err(error) => Err(relayed_refusal(&error)),
    }
}

/// Remove the document that mirrors the strategy named `name`, in the Region the AppConfig
/// call was made in.
///
/// A document Systems Manager no longer holds is one this removal has nothing left to do
/// about — a client may have deleted it itself — so that answer is a success: the mirror is
/// gone either way. Every other refusal is relayed, because the document IS still there and
/// a delete that reported success would leave the name held by a strategy that no longer
/// exists.
pub async fn remove(
    callback: &EmbeddedEmulator,
    region: &str,
    name: &str,
) -> Result<(), String> {
    let answered = ::service_common::ssm_client::ssm_client(callback, region)
        .delete_document()
        .name(name.to_string())
        .send()
        .await;
    match answered {
        Ok(_) => Ok(()),
        Err(error) if reached_no_service(&error) => Ok(()),
        Err(error) => {
            if stated_code(&error) == Some(DOCUMENT_ABSENT_CODE) {
                Ok(())
            } else {
                Err(relayed_refusal(&error))
            }
        }
    }
}

/// One refused in-process call to Systems Manager, as the SDK reports it: that service's
/// stated code and sentence, and the raw answer the status and the request id are read off.
type RefusedCall<E> = ::aws_smithy_runtime_api::client::result::SdkError<
    E,
    ::aws_smithy_runtime_api::client::orchestrator::HttpResponse,
>;

/// The refusal AppConfig states for a document call Systems Manager refused: that service's
/// own sentence, verbatim, then the clause naming the call it came from.
///
/// AppConfig words nothing here. The document is Systems Manager's resource, so what the
/// caller has to change is in that service's sentence — the name it already holds, the name
/// it will not accept, the quota that is full — and the clause states who answered, with
/// what status, under which error code and for which request, which is how a client tells a
/// document-side collision from an AppConfig-side duplicate and how a retry layer reads the
/// relayed code back out. Every fact comes off the ANSWER: the code and the sentence from
/// the refusal's own metadata, the status and the request id from the response it came in. A
/// hop that carried no answer at all is still one call, so the clause states a request id of
/// the usual form ([`new_request_id`]) and the status a client error is answered with
/// ([`UNSTATED_STATUS`]) rather than leaving out a field it states.
fn relayed_refusal<E: ProvideErrorMetadata>(error: &RefusedCall<E>) -> String {
    let answered = error.raw_response();
    let request_id = answered.map_or_else(new_request_id, |answer| {
        answered_request_id(answer.headers())
    });
    caught_exception_message(
        "",
        "",
        error.message().unwrap_or_default(),
        CaughtCall {
            service: DOCUMENT_SERVICE,
            status: answered.map_or(UNSTATED_STATUS, |answer| answer.status().as_u16()),
            code: error.code().unwrap_or(UNSTATED_CODE),
            request_id: &request_id,
        },
    )
}

/// Whether this refused call reached no Systems Manager at all ([`TRANSPORT_REFUSALS`]), in
/// which case it is not an answer ABOUT the document and nothing is relayed for it.
fn reached_no_service<E: ProvideErrorMetadata>(error: &E) -> bool {
    stated_code(error).is_some_and(|code| {
        TRANSPORT_REFUSALS
            .iter()
            .any(|refusal| code.ends_with(refusal))
    })
}

/// The error code the service that refused an in-process call stated, read through the
/// SDK's own error metadata so it is that service's code and not one invented here.
fn stated_code<E: ProvideErrorMetadata>(error: &E) -> Option<&str> {
    error.code()
}
