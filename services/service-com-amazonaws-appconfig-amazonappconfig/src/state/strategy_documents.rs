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
//! An assembly of this emulator that mounts no Systems Manager at all has no document
//! namespace for either call to reach: the hop is answered by the router rather than by that
//! service ([`TRANSPORT_REFUSALS`]), which refuses no name and reports no document, so
//! neither call is refused for it.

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

/// The error code Systems Manager refuses a create of a document name it already holds
/// with (`DocumentAlreadyExists`, "the specified document already exists"), the one refusal
/// of the write a caller acts on by choosing another name.
const DOCUMENT_TAKEN_CODE: &str = "DocumentAlreadyExists";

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
/// written: [`strategy_document_name_taken`] for the one a caller acts on by choosing
/// another name, and the answering service's own sentence for anything else it refused with
/// — a name it does not accept, its document quota ([`stated_answer`]). Nothing is written
/// here, so a caller that relays this refusal has created neither the document nor the
/// strategy.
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
        Err(error) if stated_code(&error) == Some(DOCUMENT_TAKEN_CODE) => {
            Err(strategy_document_name_taken(&strategy.name))
        }
        Err(error) => Err(stated_answer(&error)),
    }
}

/// `Message` for a create refused because the name the strategy would be saved under is one
/// the Systems Manager document namespace already holds.
///
/// AppConfig's own sentence, not the answering service's internal one: the name is derived
/// from the request's `Name`, and the clause after it names WHAT holds that name, because
/// that is what tells the caller why a name no deployment strategy of theirs carries is
/// nevertheless taken. The form is the one this service states a name collision in
/// elsewhere — `<kind> with name <name> already exists` followed by the clause that
/// identifies the holder ([`super::application_name_taken`], where the holder is another
/// application and the clause names its id and the account).
#[must_use]
pub fn strategy_document_name_taken(name: &str) -> String {
    format!("Deployment strategy with name {name} already exists as a Systems Manager document")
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
                Err(stated_answer(&error))
            }
        }
    }
}

/// Whether this refused call reached no Systems Manager at all ([`TRANSPORT_REFUSALS`]), in
/// which case it is not an answer ABOUT the document and nothing is relayed for it.
fn reached_no_service<E: ::aws_smithy_types::error::metadata::ProvideErrorMetadata>(
    error: &E,
) -> bool {
    stated_code(error).is_some_and(|code| {
        TRANSPORT_REFUSALS
            .iter()
            .any(|refusal| code.ends_with(refusal))
    })
}

/// The error code the service that refused an in-process call stated, read through the
/// SDK's own error metadata so it is that service's code and not one invented here.
fn stated_code<E: ::aws_smithy_types::error::metadata::ProvideErrorMetadata>(
    error: &E,
) -> Option<&str> {
    error.code()
}

/// The sentence to relay for a refused in-process call: the one the answering service
/// stated, verbatim.
///
/// What the caller has to change is in that sentence and nowhere else — the name that is
/// taken, the name that is not a document name, the quota that is full — so it is passed on
/// as the owning service worded it rather than re-worded or wrapped here. A refusal that
/// carried no sentence at all is reported by its CODE, which is the only thing it stated.
fn stated_answer<E: ::aws_smithy_types::error::metadata::ProvideErrorMetadata>(
    error: &E,
) -> String {
    match error.message() {
        Some(message) => message.to_string(),
        None => error.code().unwrap_or(UNSTATED_CODE).to_string(),
    }
}
