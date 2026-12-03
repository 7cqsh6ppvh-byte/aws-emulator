// SPDX-License-Identifier: CC0-1.0

//! How a function configuration that associates MORE key value stores than one function may
//! carry is REFUSED — and the sentence CloudFront words that refusal with.
//!
//! **The rule under test.** A `FunctionConfig` naming more `KeyValueStoreAssociations` than
//! the published per-function quota allows is refused with the `InvalidArgument` (HTTP 400)
//! every function-writing operation models ("An argument is invalid"), and the message that
//! refusal carries is CloudFront's own fixed sentence naming the member the associations
//! travel in:
//!
//! > The parameter KeyValueStoreAssociations is invalid; too many KeyValueStore associations
//! > per Function.
//!
//! The whole sentence is FIXED text: it names the offending member and the class of the
//! refusal, and takes no count, no store ARN and no limit from the request — so every such
//! request, whatever it names and however far past the quota it goes, reads the same, and a
//! client (CloudFormation among them, which surfaces this message as a stack event's reason)
//! can tell this refusal from any other `InvalidArgument`. A configuration AT or under the
//! quota is stored and read back.
//!
//! The rows differ along everything the rule generalises over: WHICH call stores the
//! configuration (`CreateFunction`, `UpdateFunction`, `CreateConnectionFunction` and
//! `UpdateConnectionFunction` — every operation that stores a whole `FunctionConfig`), HOW
//! far past the quota the configuration goes (one, two and three stores too many), WHICH
//! stores it names (distinct stores, and one store named twice), and which runtime the
//! configuration names.
//!
//! `KeyValueStoreAssociations` is the member `FunctionConfig` carries them in and
//! `KeyValueStoreAssociation$KeyValueStoreARN` the ARN of each
//! (`smithy_query(query="shape", shape="FunctionConfig,KeyValueStoreAssociations")`), and
//! the per-function quota is CloudFront's published "Key value stores per function" of one
//! ("You can associate a single key value store to a function"), which the crate holds as
//! `MAX_KEY_VALUE_STORE_ASSOCIATIONS`.

use std::collections::BTreeSet;

use service_com_amazonaws_cloudfront_cloudfront2020_05_31::state::MAX_KEY_VALUE_STORE_ASSOCIATIONS;
use smithy_server_runtime::MultiServiceRouter;

use crate::connection_function_lifecycle::{
    create_connection_function, describe_connection_function, Create as ConnectionCreate,
};
use crate::distribution_lifecycle::{call, emulator, Answer, API_VERSION};
use crate::function_lifecycle::{
    assert_summary, base64, create_function, create_key_value_store, describe_function, Create,
};
use crate::function_update::update_function;

/// The message CloudFront refuses a configuration past the per-function key value store
/// quota with, spelled out here so a wrong constant in the crate cannot make these
/// assertions pass.
///
/// Fixed text in whole: the member it names is the one the request carries the associations
/// in, and nothing else of the request reaches the wire.
const TOO_MANY_ASSOCIATIONS: &str = "The parameter KeyValueStoreAssociations is invalid; \
                                     too many KeyValueStore associations per Function.";

/// The error the function surface models for an argument it cannot use.
const INVALID_ARGUMENT: &str = "InvalidArgument";

/// The stage a configuration a create or an update stores is read back at.
const STAGE_DEVELOPMENT: &str = "DEVELOPMENT";

/// The two values the modelled `FunctionRuntime` enum admits
/// (`smithy_query(query="shape", shape="FunctionRuntime")`).
const RUNTIME_1_0: &str = "cloudfront-js-1.0";
const RUNTIME_2_0: &str = "cloudfront-js-2.0";

/// The smallest code `FunctionBlob` admits, so no row is refused for its code.
fn code() -> Vec<u8> {
    b"f".to_vec()
}

// ---------------------------------------------------------------------------
// The calls the rows go through
// ---------------------------------------------------------------------------

/// `PUT /2020-05-31/connection-function/{Id}` carrying `update`'s configuration and code
/// under the version `if_match`.
///
/// The connection-function update is written here rather than borrowed, because the suite
/// that owns that surface keeps its call private; the document is the one that suite's
/// `Create` builds, so the two cannot disagree about what a client sends.
async fn update_connection_function(
    router: &MultiServiceRouter,
    id: &str,
    update: &ConnectionCreate,
    if_match: &str,
) -> Answer {
    let body = format!(
        "<UpdateConnectionFunctionRequest \
         xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         {}<ConnectionFunctionCode>{}</ConnectionFunctionCode>\
         </UpdateConnectionFunctionRequest>",
        update.config_xml(),
        base64(&update.code)
    );
    call(
        router,
        "PUT",
        &format!("/{API_VERSION}/connection-function/{id}"),
        Some(&body),
        Some(if_match),
    )
    .await
}

/// One `Create` for a CloudFront function, with no tags.
fn function(
    case: &'static str,
    name: &str,
    runtime: &'static str,
    associations: Vec<String>,
) -> Create {
    Create {
        case,
        name: name.to_string(),
        comment: "associates key value stores".to_string(),
        runtime,
        code: code(),
        associations,
        tags: Vec::new(),
    }
}

/// One `Create` for a connection function, with no tags.
fn connection_function(
    case: &'static str,
    name: &str,
    runtime: &'static str,
    associations: Vec<String>,
) -> ConnectionCreate {
    ConnectionCreate {
        case,
        name: name.to_string(),
        comment: "associates key value stores".to_string(),
        runtime,
        code: code(),
        associations,
        tags: Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// The rows under test
// ---------------------------------------------------------------------------

/// Which call of the four that store a whole `FunctionConfig` a row submits its
/// configuration through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stored {
    /// `POST /2020-05-31/function`.
    FunctionCreate,
    /// `PUT /2020-05-31/function/{Name}`, over a function already holding the quota's worth
    /// of associations.
    FunctionUpdate,
    /// `POST /2020-05-31/connection-function`.
    ConnectionCreate,
    /// `PUT /2020-05-31/connection-function/{Id}`.
    ConnectionUpdate,
}

/// One configuration past the quota, and the call that submits it.
struct Row {
    case: &'static str,
    stored: Stored,
    runtime: &'static str,
    /// The `KeyValueStoreARN` of each association, every one of them naming a store this
    /// service really holds — so the row is refused for its COUNT alone.
    associations: Vec<String>,
}

/// The configurations past the quota every rule below is asserted over.
///
/// `stores` are the ARNs of key value stores this service holds; the rows go one, two and
/// three associations past [`MAX_KEY_VALUE_STORE_ASSOCIATIONS`], name distinct stores and
/// the same store twice, use each runtime the modelled enum admits, and are submitted
/// through each of the four calls that store a whole configuration.
fn rows(stores: &[String]) -> Vec<Row> {
    let over_by = |extra: usize| -> Vec<String> {
        stores
            .iter()
            .take(MAX_KEY_VALUE_STORE_ASSOCIATIONS + extra)
            .cloned()
            .collect()
    };
    vec![
        Row {
            case: "a create one store past the quota",
            stored: Stored::FunctionCreate,
            runtime: RUNTIME_2_0,
            associations: over_by(1),
        },
        Row {
            case: "a create naming one store twice",
            stored: Stored::FunctionCreate,
            runtime: RUNTIME_1_0,
            associations: vec![stores[0].clone(), stores[0].clone()],
        },
        Row {
            case: "a create three stores past the quota",
            stored: Stored::FunctionCreate,
            runtime: RUNTIME_2_0,
            associations: over_by(3),
        },
        Row {
            case: "an update one store past the quota",
            stored: Stored::FunctionUpdate,
            runtime: RUNTIME_1_0,
            associations: over_by(1),
        },
        Row {
            case: "an update two stores past the quota",
            stored: Stored::FunctionUpdate,
            runtime: RUNTIME_2_0,
            associations: over_by(2),
        },
        Row {
            case: "a connection function create one store past the quota",
            stored: Stored::ConnectionCreate,
            runtime: RUNTIME_2_0,
            associations: over_by(1),
        },
        Row {
            case: "a connection function create three stores past the quota",
            stored: Stored::ConnectionCreate,
            runtime: RUNTIME_1_0,
            associations: over_by(3),
        },
        Row {
            case: "a connection function update two stores past the quota",
            stored: Stored::ConnectionUpdate,
            runtime: RUNTIME_2_0,
            associations: over_by(2),
        },
    ]
}

/// Create as many key value stores as the widest row names, each through the control plane's
/// own `CreateKeyValueStore`, and answer the ARNs they minted.
async fn stores(router: &MultiServiceRouter) -> Vec<String> {
    let mut arns = Vec::new();
    for index in 0..MAX_KEY_VALUE_STORE_ASSOCIATIONS + 3 {
        arns.push(create_key_value_store(router, &format!("quota_store_{index}")).await);
    }
    arns
}

/// Submit `row`'s configuration through the call it names, and answer what that call
/// answered. A row submitted through an UPDATE seeds the resource it updates first, with a
/// configuration at the quota, and asserts that record still stands afterwards.
async fn refusal(router: &MultiServiceRouter, index: usize, row: &Row) -> Answer {
    let case = row.case;
    let name = format!("quota_{index}");
    match row.stored {
        Stored::FunctionCreate => {
            let create = function(case, &name, row.runtime, row.associations.clone());
            let answer = create_function(router, &create.xml()).await;
            // A refused create stores nothing: the name it asked for names no function.
            let described = describe_function(router, &name, None).await;
            assert_eq!(
                described.status, 404,
                "case {case}: the refused create must store nothing, got {} with {}",
                described.status, described.raw
            );
            answer
        }
        Stored::FunctionUpdate => {
            // The function under update holds exactly the quota's worth of associations, so
            // the update is refused for the count it submits rather than for the record.
            let seed = function(
                case,
                &name,
                row.runtime,
                stores_at_the_quota(&row.associations),
            );
            let created = create_function(router, &seed.xml()).await;
            assert_eq!(
                created.status, 201,
                "case {case}: the seed create must be accepted, got {} with {}",
                created.status, created.raw
            );
            let etag = created.header("etag").to_string();

            let update = function(case, &name, row.runtime, row.associations.clone());
            let answer = update_function(router, &name, &update, Some(&etag)).await;

            // A refused update leaves the stored configuration and its version alone.
            let described = describe_function(router, &name, None).await;
            assert_eq!(
                described.status, 200,
                "case {case}: the function under update must still be readable, got {} with {}",
                described.status, described.raw
            );
            assert_summary(&described, &seed, STAGE_DEVELOPMENT, "after the refusal");
            assert_eq!(
                described.header("etag"),
                etag,
                "case {case}: the refused update must leave the version token alone, got {}",
                described.raw
            );
            answer
        }
        Stored::ConnectionCreate => {
            let create = connection_function(case, &name, row.runtime, row.associations.clone());
            let answer = create_connection_function(router, &create.xml()).await;
            let described = describe_connection_function(router, &name, None).await;
            assert_eq!(
                described.status, 404,
                "case {case}: the refused create must store nothing, got {} with {}",
                described.status, described.raw
            );
            answer
        }
        Stored::ConnectionUpdate => {
            let seed = connection_function(
                case,
                &name,
                row.runtime,
                stores_at_the_quota(&row.associations),
            );
            let created = create_connection_function(router, &seed.xml()).await;
            assert_eq!(
                created.status, 201,
                "case {case}: the seed create must be accepted, got {} with {}",
                created.status, created.raw
            );
            let id = created
                .root()
                .find_text("Id")
                .unwrap_or_else(|| panic!("case {case}: the create carries an Id: {}", created.raw))
                .to_string();
            let etag = created.header("etag").to_string();

            let update = connection_function(case, &name, row.runtime, row.associations.clone());
            let answer = update_connection_function(router, &id, &update, &etag).await;

            let described = describe_connection_function(router, &id, None).await;
            assert_eq!(
                described.status, 200,
                "case {case}: the connection function under update must still be readable, got \
                 {} with {}",
                described.status, described.raw
            );
            assert_eq!(
                described.header("etag"),
                etag,
                "case {case}: the refused update must leave the version token alone, got {}",
                described.raw
            );
            answer
        }
    }
}

/// The first [`MAX_KEY_VALUE_STORE_ASSOCIATIONS`] associations of `associations` — a
/// configuration AT the quota, which is what the resource a refused update is submitted
/// against is seeded with.
fn stores_at_the_quota(associations: &[String]) -> Vec<String> {
    associations
        .iter()
        .take(MAX_KEY_VALUE_STORE_ASSOCIATIONS)
        .cloned()
        .collect()
}

/// The `<Message>` of a restXml error envelope, or `""`.
fn message(answer: &Answer) -> &str {
    answer.root().find_text("Message").unwrap_or_default()
}

// ---------------------------------------------------------------------------
// The rules
// ---------------------------------------------------------------------------

/// Every configuration past the per-function quota is refused with the modelled
/// `InvalidArgument` (HTTP 400), carrying CloudFront's own fixed sentence — the SAME sentence
/// for every row, whichever call stores the configuration, however far past the quota it goes
/// and whatever stores it names.
#[tokio::test]
async fn a_configuration_past_the_per_function_quota_is_refused_with_cloudfronts_sentence() {
    let router = emulator();
    let arns = stores(&router).await;
    let mut messages = BTreeSet::new();

    for (index, row) in rows(&arns).into_iter().enumerate() {
        let case = row.case;
        let answer = refusal(&router, index, &row).await;

        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400, got {} with {}",
            answer.status, answer.raw
        );
        assert_eq!(
            answer.error_code(),
            INVALID_ARGUMENT,
            "case {case:?}: expected {INVALID_ARGUMENT}, got {:?} in {}",
            answer.error_code(),
            answer.raw
        );
        assert_eq!(
            message(&answer),
            TOO_MANY_ASSOCIATIONS,
            "case {case:?}: expected {TOO_MANY_ASSOCIATIONS:?}, got {:?}",
            message(&answer)
        );
        messages.insert(message(&answer).to_string());
    }

    assert_eq!(
        messages.len(),
        1,
        "the sentence is fixed text, so every row must read the same, got {messages:?}"
    );
}

/// The sentence takes NOTHING from the request: no count of the associations submitted, no
/// limit, and no store ARN or name. It carries no digit at all, so neither the count nor the
/// quota can be in it, and none of the ARNs the row named appears.
#[tokio::test]
async fn the_sentence_carries_no_count_no_limit_and_no_store_from_the_request() {
    let router = emulator();
    let arns = stores(&router).await;

    for (index, row) in rows(&arns).into_iter().enumerate() {
        let case = row.case;
        let submitted = row.associations.clone();
        let answer = refusal(&router, index, &row).await;
        let reason = message(&answer);

        assert!(
            !reason.chars().any(|character| character.is_ascii_digit()),
            "case {case:?}: the sentence states no count and no limit, got {reason:?}"
        );
        for arn in &submitted {
            assert!(
                !reason.contains(arn.as_str()),
                "case {case:?}: the sentence names no store, got {reason:?}"
            );
            let id = arn.rsplit('/').next().unwrap_or_default();
            assert!(
                !id.is_empty() && !reason.contains(id),
                "case {case:?}: the sentence names no store id, got {reason:?}"
            );
        }
        assert!(
            reason.contains("KeyValueStoreAssociations"),
            "case {case:?}: the sentence names the member the associations travel in, got \
             {reason:?}"
        );
    }
}

/// The quota's own boundary: a configuration AT it — and one naming no store at all — is
/// stored and read back, through both the create and the update, so the refusal above is the
/// count past the quota rather than any association at all.
#[tokio::test]
async fn a_configuration_at_or_under_the_quota_is_stored_and_read_back() {
    let router = emulator();
    let arns = stores(&router).await;
    let at_the_quota: Vec<String> = arns
        .iter()
        .take(MAX_KEY_VALUE_STORE_ASSOCIATIONS)
        .cloned()
        .collect();

    // (case, the associations the create carries, the associations an update then stores)
    let rows: [(&'static str, Vec<String>, Vec<String>); 2] = [
        (
            "no association, then one at the quota",
            Vec::new(),
            at_the_quota.clone(),
        ),
        (
            "the quota's worth, then none",
            at_the_quota.clone(),
            Vec::new(),
        ),
    ];

    for (index, (case, created_with, updated_to)) in rows.into_iter().enumerate() {
        let name = format!("within_quota_{index}");
        let create = function(case, &name, RUNTIME_2_0, created_with);
        let created = create_function(&router, &create.xml()).await;
        assert_eq!(
            created.status, 201,
            "case {case:?}: a configuration within the quota must be stored, got {} with {}",
            created.status, created.raw
        );
        assert_summary(&created, &create, STAGE_DEVELOPMENT, "the create");

        let described = describe_function(&router, &name, None).await;
        assert_eq!(
            described.status, 200,
            "case {case:?}: the stored function must be readable, got {} with {}",
            described.status, described.raw
        );
        assert_summary(&described, &create, STAGE_DEVELOPMENT, "the describe");

        let update = function(case, &name, RUNTIME_1_0, updated_to);
        let answer = update_function(
            &router,
            &name,
            &update,
            Some(created.header("etag")),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: an update within the quota must be stored, got {} with {}",
            answer.status, answer.raw
        );
        assert_summary(&answer, &update, STAGE_DEVELOPMENT, "the update");

        let read_back = describe_function(&router, &name, None).await;
        assert_eq!(
            read_back.status, 200,
            "case {case:?}: the updated function must be readable, got {} with {}",
            read_back.status, read_back.raw
        );
        assert_summary(&read_back, &update, STAGE_DEVELOPMENT, "after the update");
    }

    // The same boundary on the connection function surface, whose configuration is the same
    // shape and carries the same quota.
    let connection = connection_function(
        "a connection function at the quota",
        "within_quota_connection",
        RUNTIME_2_0,
        at_the_quota.clone(),
    );
    let created = create_connection_function(&router, &connection.xml()).await;
    assert_eq!(
        created.status, 201,
        "a connection function configuration within the quota must be stored, got {} with {}",
        created.status, created.raw
    );
    let described = describe_connection_function(&router, &connection.name, None).await;
    assert_eq!(
        described.status, 200,
        "the stored connection function must be readable, got {} with {}",
        described.status, described.raw
    );
    let reported: Vec<String> = described
        .root()
        .at("ConnectionFunctionConfig/KeyValueStoreAssociations/Items")
        .map(|items| {
            items
                .children_named("KeyValueStoreAssociation")
                .iter()
                .map(|association| {
                    association
                        .text_at("KeyValueStoreARN")
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        reported, at_the_quota,
        "the stored connection function must report the association it was created with, got \
         {reported:?}"
    );
}
