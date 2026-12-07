// SPDX-License-Identifier: CC0-1.0

//! A refusal of the Systems Manager hop a replicated deployment strategy's document is
//! written through is RELAYED to the AppConfig caller, not re-worded.
//!
//! The rule under test, in one sentence: the document a `ReplicateTo` of `SSM_DOCUMENT` asks
//! for is Systems Manager's resource (`ReplicateTo` is "save the deployment strategy to a
//! Systems Manager (SSM) document",
//! `smithy_query(query="operation",operation="CreateDeploymentStrategy")`), so a refusal of
//! that write is that service's answer and AppConfig reports it verbatim inside the clause
//! the SDK layer that relayed the call states around a failed call — `<that service's own
//! sentence> (Service: AWSSimpleSystemsManagement; Status Code: <the status it answered>;
//! Error Code: <the code it answered under>; Request ID: <that call's own id>; Proxy: null)`
//! — under AppConfig's own `BadRequestException` at HTTP 400 ("the input fails to satisfy the
//! constraints specified by an Amazon Web Services service", one of
//! `CreateDeploymentStrategy`'s three modelled errors).
//!
//! What a client does with that is why it matters: the relayed code is how a caller tells a
//! document-side name collision from an AppConfig-side duplicate strategy, and how a retry
//! layer recognises a throttle, so an AppConfig-authored paraphrase loses the only thing it
//! could branch on.
//!
//! Every row's expectation is read off the ANSWER Systems Manager itself gives for the same
//! document name — the suite asks that service directly for it — so nothing below transcribes
//! a value out of one run, and a row whose refusal AppConfig re-words fails whatever the
//! wording is. The rows differ along what the rule generalises over: WHY the document service
//! refused (a name it already holds, a name prefix it reserves for itself, a name shorter
//! than a document name may be, a name outside the characters one takes), who holds a
//! contested name (a client's own document, an earlier replicated strategy's), and which
//! error code the refusal carries.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_appconfig_amazonappconfig::state::strategy_documents::REPLICATE_TO_SSM_DOCUMENT;
use service_common::query_error_envelope::is_request_id;

use crate::appconfig_workflow::Answer;
use crate::deployment_strategy_ssm_document_mirror::{
    command_document_body, create_strategy, emulator, ssm,
};

/// Systems Manager's name as the SDK layer that relayed the call reports it, which the
/// relayed clause attributes the failure to.
const DOCUMENT_SERVICE: &str = "AWSSimpleSystemsManagement";

/// The clause's last field: nothing proxies an in-process call, which the rendering states
/// rather than leaving out.
const NO_PROXY: &str = "; Proxy: null)";

/// Who already holds the document name a row asks to replicate onto — or nobody, for a row
/// whose name the document service refuses on its own account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holder {
    /// Nothing holds the name: what the document service refuses is the NAME itself.
    Nobody,
    /// A client created a document of this name through Systems Manager's own front door.
    AClientsDocument,
    /// An earlier strategy replicated to a document of this name.
    AnEarlierStrategy,
}

/// The `CreateDeploymentStrategy` body a row sends: the rollout criteria are beside the
/// point here, so every row sends the same ones and differs only in the name it replicates
/// under.
fn strategy_body(name: &str) -> Value {
    json!({
        "Name": name,
        "DeploymentDurationInMinutes": 0,
        "FinalBakeTimeInMinutes": 0,
        "GrowthFactor": 100,
        "ReplicateTo": REPLICATE_TO_SSM_DOCUMENT,
    })
}

/// Take the document name `name` the way a row says it was taken, so the hop AppConfig makes
/// next is refused for that reason.
async fn hold_the_name(case: &str, router: &MultiServiceRouter, name: &str, holder: Holder) {
    match holder {
        Holder::Nobody => {}
        Holder::AClientsDocument => {
            let (status, answer) = ssm(router, "CreateDocument", &command_document_body(name)).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the client's own document must be created, got {status} / {answer}"
            );
        }
        Holder::AnEarlierStrategy => {
            let created = create_strategy(router, &strategy_body(name)).await;
            assert_eq!(
                created.status,
                201,
                "case {case:?}: the first replicated strategy must be created, got {} / {}",
                created.status,
                String::from_utf8_lossy(&created.body)
            );
        }
    }
}

/// What Systems Manager ITSELF answers a create of the document `name` with: the HTTP
/// status, the error code and the sentence.
///
/// Asked of that service directly, so a row's expectation is the answer AppConfig has to
/// relay rather than text written out here. Answers `(status, code, sentence)`.
async fn refused_by_the_document_service(
    case: &str,
    router: &MultiServiceRouter,
    name: &str,
) -> (u16, String, String) {
    let (status, answer) = ssm(router, "CreateDocument", &command_document_body(name)).await;
    assert_ne!(
        status, 200,
        "case {case:?}: Systems Manager must refuse a document named {name:?} for this row, \
         got {answer}"
    );
    // The wire code is the `__type` the protocol states it in, without the namespace the
    // document service may qualify it with — which is the code an SDK reads off such an
    // answer, and so the code the relayed clause states.
    let stated = answer["__type"].as_str().unwrap_or_default();
    let code = stated
        .split('#')
        .next_back()
        .unwrap_or(stated)
        .split(':')
        .next()
        .unwrap_or(stated)
        .to_string();
    assert!(
        !code.is_empty(),
        "case {case:?}: the document service's refusal states no error code: {answer}"
    );
    // Either spelling the refusals of that service carry their sentence under: its modelled
    // errors declare `Message`, and a refusal of the request's shape states `message`.
    let sentence = ["Message", "message"]
        .into_iter()
        .find_map(|member| answer[member].as_str())
        .unwrap_or_else(|| {
            panic!("case {case:?}: the document service's refusal states no sentence: {answer}")
        })
        .to_string();
    (status, code, sentence)
}

/// The request id the relayed clause of `refused` names, having asserted everything around
/// it: the sentence the document service worded, the service that answered, the status and
/// the code it answered under, and the proxy there is none of.
fn relayed_request_id(
    case: &str,
    refused: &Answer,
    status: u16,
    code: &str,
    sentence: &str,
) -> String {
    assert_eq!(
        refused.status,
        400,
        "case {case:?}: a refused document hop must refuse the create with 400, got {} / {}",
        refused.status,
        String::from_utf8_lossy(&refused.body)
    );
    assert_eq!(
        refused.error_code(),
        "BadRequestException",
        "case {case:?}: expected BadRequestException, got {}",
        String::from_utf8_lossy(&refused.body)
    );
    assert!(
        refused.string("Id").is_none(),
        "case {case:?}: a refused create reports no strategy, got {}",
        String::from_utf8_lossy(&refused.body)
    );
    let message = refused
        .string("Message")
        .unwrap_or_else(|| String::from_utf8_lossy(&refused.body).to_string());
    let head = format!(
        "{sentence} (Service: {DOCUMENT_SERVICE}; Status Code: {status}; Error Code: {code}; \
         Request ID: "
    );
    assert!(
        message.starts_with(&head),
        "case {case:?}: expected the refusal to relay the document service's own answer and \
         start {head:?}, got {message:?}"
    );
    assert!(
        message.ends_with(NO_PROXY),
        "case {case:?}: expected the refusal to end {NO_PROXY:?}, got {message:?}"
    );
    let request_id = message
        .strip_prefix(&head)
        .and_then(|rest| rest.strip_suffix(NO_PROXY))
        .unwrap_or_default()
        .to_string();
    assert!(
        is_request_id(&request_id),
        "case {case:?}: the clause must name the relayed call by a request id, got \
         {request_id:?} in {message:?}"
    );
    request_id
}

/// RULE: a `CreateDeploymentStrategy` whose document write Systems Manager refuses is
/// refused with that service's own sentence, inside the clause naming the relayed call.
#[tokio::test]
async fn a_refused_document_write_relays_the_document_services_own_failure() {
    // (case, the name to replicate under, who holds it)
    let rows = [
        (
            "a name a client's own document holds",
            "relayed-collision",
            Holder::AClientsDocument,
        ),
        (
            "a name an earlier replicated strategy holds",
            "relayed-mirror-collision",
            Holder::AnEarlierStrategy,
        ),
        // The document service reserves the `aws` family of name prefixes
        // (`CreateDocument`'s `Name` doc), and admits only
        // `^[a-zA-Z0-9_\-.]{3,128}$` as a document name — all three of which an AppConfig
        // `Name` (`@length 1..64`, no pattern) can ask to replicate under.
        (
            "a name prefix the document service reserves",
            "aws-relayed-reserved",
            Holder::Nobody,
        ),
        (
            "a name shorter than a document name may be",
            "ab",
            Holder::Nobody,
        ),
        (
            "a name outside the characters a document name takes",
            "relayed refusal",
            Holder::Nobody,
        ),
    ];
    for (case, name, holder) in rows {
        let router = emulator();
        hold_the_name(case, &router, name, holder).await;
        let (status, code, sentence) = refused_by_the_document_service(case, &router, name).await;
        let refused = create_strategy(&router, &strategy_body(name)).await;
        relayed_request_id(case, &refused, status, &code, &sentence);
    }
}

/// RULE: the request id in the clause belongs to the relayed CALL, so two refused creates of
/// the one contested name never report the same one.
#[tokio::test]
async fn each_relayed_document_refusal_names_its_own_call() {
    let case = "two creates onto one taken document name";
    let router = emulator();
    let name = "relayed-twice";
    hold_the_name(case, &router, name, Holder::AClientsDocument).await;
    let (status, code, sentence) = refused_by_the_document_service(case, &router, name).await;

    let first = create_strategy(&router, &strategy_body(name)).await;
    let first_id = relayed_request_id(case, &first, status, &code, &sentence);
    let second = create_strategy(&router, &strategy_body(name)).await;
    let second_id = relayed_request_id(case, &second, status, &code, &sentence);
    assert_ne!(
        first_id, second_id,
        "case {case:?}: expected each relayed call its own request id, got {first_id:?} twice"
    );
}
