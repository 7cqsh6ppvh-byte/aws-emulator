// SPDX-License-Identifier: CC0-1.0

//! Which SENTENCE each configuration operation answers an unknown `ConfigurationId`
//! with, driven over the wire through the same dispatch path the front door uses.
//!
//! RULE: an error message belongs to the OPERATION that answers it, not to the resource
//! it is about, so an operation whose recorded wording differs from its siblings' states
//! the same failure in its own fixed text, with only the values the request carried
//! interpolated: `UpdateConfiguration` answers a `ConfigurationId` that names no
//! configuration `Configuration ID [<id>] could not be found. Check the ID and try
//! again.`, while the operations that READ a configuration answer `Configuration ID
//! [<id>] can't be found. Make sure it exists.` — the status (404), the error code
//! (`NotFoundException`) and `errorAttribute` are the same on every one.
//!
//! The operations this covers are the whole configuration surface the model binds that
//! resolves a `ConfigurationId` — `UpdateConfiguration`, `DeleteConfiguration`,
//! `DescribeConfiguration`, `DescribeConfigurationRevision`, `ListConfigurationRevisions`
//! (`smithy_query(query="digest",
//! model_path="services/service-com-amazonaws-mq-mq/smithy-model/com-amazonaws-mq-mq.json")`)
//! — and the tables span what the rule generalises over: every id form
//! `IDS_NAMING_NOTHING` holds crossed with every one of those operations, and, for the
//! write path, each engine's own document form, a `Data` that is not a document at all,
//! and the call sent with and without a `Description` — none of which the sentence may
//! depend on.

use serde_json::Value;

use service_com_amazonaws_mq_mq::state::FIRST_CONFIGURATION_REVISION;

use crate::broker_lifecycle::{string_at, Mq};
use crate::configuration_wire_form::{base64_data, IDS_NAMING_NOTHING};

/// Each operation that resolves a `ConfigurationId`, and the part of Amazon MQ's
/// not-found sentence that follows the bracketed id.
///
/// Source: the recorded Amazon MQ refusals — `UpdateConfiguration`'s own wording, and
/// the one the read paths share. The bracketed id is the value the request carried, so it
/// is not part of the fixed text.
pub(crate) const NOT_FOUND_WORDING: &[(&str, &str)] = &[
    ("UpdateConfiguration", "could not be found. Check the ID and try again."),
    ("DeleteConfiguration", "can't be found. Make sure it exists."),
    ("DescribeConfiguration", "can't be found. Make sure it exists."),
    (
        "DescribeConfigurationRevision",
        "can't be found. Make sure it exists.",
    ),
    (
        "ListConfigurationRevisions",
        "can't be found. Make sure it exists.",
    ),
];

/// Amazon MQ's whole sentence for `operation` asked about a `ConfigurationId` that names
/// no configuration: that operation's fixed text with the requested id interpolated.
pub(crate) fn expected_message(operation: &str, configuration_id: &str) -> String {
    let (_, tail) = NOT_FOUND_WORDING
        .iter()
        .find(|(name, _)| *name == operation)
        .unwrap_or_else(|| panic!("no not-found wording recorded for {operation}"));
    format!("Configuration ID [{configuration_id}] {tail}")
}

/// A `Data` value per form a caller plausibly sends: each engine's own document form
/// (`Data` is "the base64-encoded XML configuration" for ActiveMQ, "the base64-encoded
/// Cuttlefish configuration" for RabbitMQ — `smithy_query(query="doc",
/// shape="UpdateConfigurationRequest", member="Data")`) and base64 of something that is
/// no configuration document at all.
fn data_forms() -> Vec<(&'static str, String)> {
    vec![
        (
            "ActiveMQ XML",
            base64_data("<broker xmlns=\"http://activemq.apache.org/schema/core\"/>"),
        ),
        ("RabbitMQ Cuttlefish", base64_data("consumer_timeout = 1800000\n")),
        ("not a configuration document", base64_data("just some text")),
    ]
}

/// Every refusal of an unknown `ConfigurationId`, for the operation it was asked of.
async fn refusals(mq: &Mq, id: &str) -> Vec<(&'static str, (u16, String, Value))> {
    vec![
        (
            "UpdateConfiguration",
            mq.update_configuration(id, &base64_data("<broker/>"), None)
                .await,
        ),
        ("DeleteConfiguration", mq.delete_configuration(id).await),
        ("DescribeConfiguration", mq.describe_configuration(id).await),
        (
            "DescribeConfigurationRevision",
            mq.describe_configuration_revision(id, &FIRST_CONFIGURATION_REVISION.to_string())
                .await,
        ),
        (
            "ListConfigurationRevisions",
            mq.list_configuration_revisions(id, "").await,
        ),
    ]
}

/// RULE: each operation answers the unknown id with ITS OWN sentence, while the status,
/// the error code and the member named at fault are the same on all of them.
#[tokio::test]
async fn each_operation_words_an_unknown_configuration_id_its_own_way() {
    let mq = Mq::new("us-east-1");

    // A live configuration exists, so each refusal below is about the id asked for
    // rather than about an empty store.
    let (status, _code, created) = mq.create_configuration("cfg-wording-live").await;
    assert_eq!(status, 200, "setup: expected 200, got {created:?}");

    for id in IDS_NAMING_NOTHING {
        for (operation, (status, code, body)) in refusals(&mq, id).await {
            let case = format!("{operation} on {id:?}");
            assert_eq!(
                status, 404,
                "case {case:?}: expected 404, got {status} {code:?} {body:?}"
            );
            assert_eq!(
                code, "NotFoundException",
                "case {case:?}: expected NotFoundException, got {code:?} {body:?}"
            );
            assert_eq!(
                string_at(&body, "/message"),
                expected_message(operation, id),
                "case {case:?}: expected this operation's own not-found sentence, got {body:?}"
            );
            assert_eq!(
                body.pointer("/errorAttribute").and_then(Value::as_str),
                Some("configuration-id"),
                "case {case:?}: the refusal must name the input at fault, got {body:?}"
            );
        }
    }
}

/// RULE, the part that makes the two wordings distinguishable: the write path's sentence
/// is NOT the read paths', for the same id, so a client that tells the write-path refusal
/// from the read-path one by its text can.
#[tokio::test]
async fn the_write_path_sentence_differs_from_the_read_path_sentence() {
    let mq = Mq::new("us-east-1");

    for id in IDS_NAMING_NOTHING {
        let (_status, _code, updated) = mq
            .update_configuration(id, &base64_data("<broker/>"), None)
            .await;
        let (_status, _code, described) = mq.describe_configuration(id).await;

        let write = string_at(&updated, "/message");
        let read = string_at(&described, "/message");
        assert_ne!(
            write, read,
            "case {id:?}: UpdateConfiguration must not reuse DescribeConfiguration's \
             not-found sentence, got {write:?} for both"
        );
        assert!(
            write.contains(id) && read.contains(id),
            "case {id:?}: each sentence names the id the request carried, got {write:?} and \
             {read:?}"
        );
    }
}

/// RULE, the invariant half: the write path's sentence is its fixed text plus the id the
/// request carried, so nothing else the request holds — the document form, whether a
/// `Description` is sent — may change it, and the refusal creates nothing.
#[tokio::test]
async fn the_write_path_sentence_depends_only_on_the_requested_id() {
    let mq = Mq::new("us-east-1");

    for id in IDS_NAMING_NOTHING {
        for (form, data) in data_forms() {
            for description in [None, Some("never applied")] {
                let case = format!("{id:?} with {form} data, description={description:?}");
                let (status, code, body) = mq.update_configuration(id, &data, description).await;
                assert_eq!(
                    status, 404,
                    "case {case:?}: expected 404, got {status} {code:?} {body:?}"
                );
                assert_eq!(
                    code, "NotFoundException",
                    "case {case:?}: expected NotFoundException, got {code:?} {body:?}"
                );
                assert_eq!(
                    string_at(&body, "/message"),
                    expected_message("UpdateConfiguration", id),
                    "case {case:?}: expected UpdateConfiguration's own sentence, got {body:?}"
                );
            }
        }

        // The refused write made no configuration under the id it named: reading it back
        // is still the read path's own not-found refusal.
        let (status, code, body) = mq.describe_configuration(id).await;
        assert_eq!(
            status, 404,
            "case {id:?}: a refused write must create nothing, got {status} {code:?} {body:?}"
        );
        assert_eq!(
            string_at(&body, "/message"),
            expected_message("DescribeConfiguration", id),
            "case {id:?}: the read path keeps its own sentence, got {body:?}"
        );
    }
}
