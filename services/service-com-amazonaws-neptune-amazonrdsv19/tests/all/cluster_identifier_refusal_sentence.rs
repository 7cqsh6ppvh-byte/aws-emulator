// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SENTENCE a DB cluster identifier outside the documented grammar
//! is refused with.
//!
//! The rule under test: a create whose `DBClusterIdentifier` falls outside the identifier
//! grammar the member documents ("Must contain from 1 to 63 letters, numbers, or hyphens.
//! First character must be a letter. Cannot end with a hyphen or contain two consecutive
//! hyphens." — `smithy_query(query="doc", shape="CreateDBClusterMessage",
//! member="DBClusterIdentifier")`) is refused with HTTP 400 whose message is the ONE fixed
//! verdict this front door words that class with, followed by the rejected identifier
//! exactly as the request spelled it. Which half of the grammar was broken changes nothing
//! about the sentence, and the member's name never appears in it.
//!
//! The table spans what the rule generalises over: WHICH part of the grammar the value
//! breaks (a disallowed character, a leading digit, a leading or trailing hyphen, two
//! consecutive hyphens, a length past the published bound) and the SHAPE of the value
//! (upper case, punctuation, non-ASCII, the published length bound plus one). The recorded
//! case — an identifier carrying underscores, upper case and `!` — is one row. A second
//! table pins the other side of the rule: a value INSIDE the grammar, including each
//! published length bound, is served and stored.
//!
//! Every call goes over the awsQuery wire through the harness this test target shares
//! (`db_cluster_lifecycle::Neptune`), so each assertion reads the XML the emulator answered.

use crate::db_cluster_lifecycle::Neptune;

/// The published length bound on the member: "Must contain from 1 to 63 letters, numbers,
/// or hyphens."
const IDENTIFIER_MAX_LEN: usize = 63;

/// The awsQuery `<Error><Code>` this front door refuses an unmodelled input rule with.
const REFUSAL_CODE: &str = "ValidationException";

/// The refusal sentence, written out here rather than read from the crate so a drift in it
/// fails this test: the fixed verdict, then the identifier the request carried.
fn expected_sentence(identifier: &str) -> String {
    format!("Invalid database cluster identifier:  {identifier}")
}

/// `CreateDBCluster` for a Neptune cluster under `identifier`.
async fn create_cluster(neptune: &Neptune, identifier: &str) -> crate::db_cluster_lifecycle::Reply {
    neptune
        .call(
            "CreateDBCluster",
            &[("DBClusterIdentifier", identifier), ("Engine", "neptune")],
        )
        .await
}

#[tokio::test]
async fn an_identifier_outside_the_grammar_is_refused_with_the_one_echoing_sentence() {
    let neptune = Neptune::new();
    // One character past the published bound.
    let too_long = format!("c{}", "a".repeat(IDENTIFIER_MAX_LEN));

    // (case, the identifier the request carries)
    let rows: [(&str, String); 9] = [
        (
            "underscores, upper case and punctuation",
            "Bad_Name!".to_string(),
        ),
        ("an underscore alone", "graph_one".to_string()),
        ("a dot", "graph.one".to_string()),
        ("a leading digit", "9graph".to_string()),
        ("a leading hyphen", "-graph".to_string()),
        ("a trailing hyphen", "graph-".to_string()),
        ("two consecutive hyphens", "gr--aph".to_string()),
        ("a non-ASCII letter", "gráph".to_string()),
        (
            "one character past the published length bound",
            too_long.clone(),
        ),
    ];

    for (case, identifier) in rows {
        let refused = create_cluster(&neptune, &identifier).await;
        assert_eq!(
            (refused.status, refused.error_code()),
            (400, REFUSAL_CODE.to_string()),
            "case {case:?}: expected HTTP 400 {REFUSAL_CODE}, got HTTP {} with body {}",
            refused.status,
            refused.body
        );
        let expected = expected_sentence(&identifier);
        let message = refused.error_message();
        assert_eq!(
            message, expected,
            "case {case:?}: expected the message {expected:?}, got {message:?}"
        );
        // The rejected value travels verbatim: neither lowercased nor otherwise rewritten.
        assert!(
            message.ends_with(&identifier),
            "case {case:?}: expected the message to end with the identifier the request \
             carried ({identifier:?}), got {message:?}"
        );
        // The sentence states the verdict only: it names neither the member nor the grammar.
        for absent in ["DBClusterIdentifier", "hyphen", "letter"] {
            assert!(
                !message.contains(absent),
                "case {case:?}: the sentence says nothing of {absent:?}, got {message:?}"
            );
        }

        // Nothing was persisted under the rejected identifier.
        let described = neptune
            .call(
                "DescribeDBClusters",
                &[("DBClusterIdentifier", identifier.as_str())],
            )
            .await;
        assert_ne!(
            described.status, 200,
            "case {case:?}: the refused create stored nothing, so a describe of \
             {identifier:?} must not be served, got body {}",
            described.body
        );
    }
}

#[tokio::test]
async fn an_identifier_inside_the_grammar_is_served_and_stored_lowercased() {
    let neptune = Neptune::new();
    // The longest identifier the member admits.
    let longest = format!("c{}", "a".repeat(IDENTIFIER_MAX_LEN - 1));

    // (case, the identifier the request carries)
    let rows: [(&str, String); 5] = [
        (
            "a single letter: the published minimum length",
            "c".to_string(),
        ),
        ("letters, digits and hyphens", "emu-graph-2024-01".to_string()),
        ("upper case inside the grammar", "EMU-Graph".to_string()),
        ("at the published maximum length", longest.clone()),
        (
            "a hyphen that is neither leading nor trailing",
            "a-b".to_string(),
        ),
    ];

    for (case, identifier) in rows {
        let created = create_cluster(&neptune, &identifier).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: {identifier:?} is inside the grammar and must be served, got \
             HTTP {} with body {}",
            created.status, created.body
        );
        // "This parameter is stored as a lowercase string."
        let stored = identifier.to_ascii_lowercase();
        let described = neptune
            .call("DescribeDBClusters", &[("DBClusterIdentifier", &stored)])
            .await;
        assert_eq!(
            (
                described.status,
                described.field(&[
                    "DescribeDBClustersResult",
                    "DBClusters",
                    "DBCluster",
                    "DBClusterIdentifier"
                ])
            ),
            (200, stored.clone()),
            "case {case:?}: expected the create to store {stored:?}, got body {}",
            described.body
        );
    }
}
