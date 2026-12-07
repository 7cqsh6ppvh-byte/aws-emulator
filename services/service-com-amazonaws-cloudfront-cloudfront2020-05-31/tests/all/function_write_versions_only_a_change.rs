// SPDX-License-Identifier: CC0-1.0

//! What a function write SPENDS a version token on, end to end over HTTP.
//!
//! RULE: a function's version token is the optimistic-concurrency token of the stage it
//! belongs to, and what it identifies is the code and the configuration that stage HOLDS —
//! `UpdateFunction` takes "the current version (ETag value) of the function that you are
//! updating" and answers "the version identifier for the current version of the CloudFront
//! function". So a write mints a new token exactly when it CHANGES what the stage holds: a
//! write storing the code and the configuration already there leaves the token and the
//! stage's `LastModifiedTime` where they are, and a REFUSED write leaves them too. A caller
//! that read a token and then wrote what was already stored — which is what a
//! configuration-restoring tool does — still holds the current token, so its next write is
//! answered the decision for ITS request rather than a lost-update conflict, and a reader
//! cannot tell an unchanged function apart from itself.
//!
//! The rows differ along what the rule generalises over — WHICH member a write changes, and
//! whether it changes one at all: each member of the stored stage on its own (the comment,
//! the runtime, the code, the key value store association in both directions), a write that
//! changes none of them (with and without an association already stored), and a write
//! refused by the published association quota. The same rule holds on both function
//! surfaces, so the last test states it for `UpdateConnectionFunction` as well.
//!
//! Both stages are read: a publish COPIES the `DEVELOPMENT` token into `LIVE`, so a write
//! that versions nothing leaves the token every stage reports.

use service_com_amazonaws_cloudfront_cloudfront2020_05_31::state::{
    FUNCTION_STAGE_DEVELOPMENT, FUNCTION_STAGE_LIVE, TOO_MANY_KEY_VALUE_STORE_ASSOCIATIONS_MESSAGE,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::connection_function_lifecycle::{
    create_connection_function, describe_connection_function, key_value_store_arn, member,
};
use crate::connection_function_update::{creation, update_connection_function};
use crate::distribution_lifecycle::{emulator, is_version_token};
use crate::function_lifecycle::{
    create_key_value_store, describe_function, Create, VIEWER_REQUEST_CODE,
};
use crate::function_publish::publish_function;
use crate::function_update::{assert_stored, function, seed, update_function, UPDATE_ETAG_HEADER};

/// The two values the modelled `FunctionRuntime` enum admits
/// (`smithy_query(query="shape", shape="FunctionRuntime")`), so a row that moves the runtime
/// moves it between values the service accepts.
const RUNTIME_1_0: &str = "cloudfront-js-1.0";
const RUNTIME_2_0: &str = "cloudfront-js-2.0";

/// One row: the function to create, the write to apply to it, and whether that write changes
/// what the `DEVELOPMENT` stage holds — which is what decides whether it mints a token.
struct Row {
    case: &'static str,
    create: Create,
    write: Create,
    changes_the_stage: bool,
}

/// The create-and-write pairs the rule is asserted over: one row per member a write can
/// change, and the rows that change none.
///
/// `kvs_arn` is the ARN of a key value store this service holds, so a row that associates one
/// names a store that really exists.
fn rows(kvs_arn: &str) -> Vec<Row> {
    let stored = |name: &str, comment: &str, runtime: &'static str, code: &[u8]| {
        function(
            "a write of a stored function",
            name,
            comment,
            runtime,
            code.to_vec(),
        )
    };
    let associating = |create: Create| Create {
        associations: vec![kvs_arn.to_string()],
        ..create
    };
    vec![
        Row {
            case: "a write of exactly the stored code and configuration",
            create: stored(
                "versions_nothing",
                "the stored comment",
                RUNTIME_2_0,
                VIEWER_REQUEST_CODE.as_bytes(),
            ),
            write: stored(
                "versions_nothing",
                "the stored comment",
                RUNTIME_2_0,
                VIEWER_REQUEST_CODE.as_bytes(),
            ),
            changes_the_stage: false,
        },
        Row {
            case: "a write of exactly what is stored, association included",
            create: associating(stored(
                "versions_nothing_with_a_store",
                "reads the catalog",
                RUNTIME_2_0,
                b"f",
            )),
            write: associating(stored(
                "versions_nothing_with_a_store",
                "reads the catalog",
                RUNTIME_2_0,
                b"f",
            )),
            changes_the_stage: false,
        },
        Row {
            case: "the comment changes and nothing else",
            create: stored("comment_changes", "before", RUNTIME_2_0, b"f"),
            write: stored("comment_changes", "after", RUNTIME_2_0, b"f"),
            changes_the_stage: true,
        },
        Row {
            case: "the runtime changes and nothing else",
            create: stored("runtime_changes", "steady", RUNTIME_2_0, b"f"),
            write: stored("runtime_changes", "steady", RUNTIME_1_0, b"f"),
            changes_the_stage: true,
        },
        Row {
            case: "one byte of the code changes and nothing else",
            create: stored(
                "code_changes",
                "steady",
                RUNTIME_2_0,
                VIEWER_REQUEST_CODE.as_bytes(),
            ),
            write: stored(
                "code_changes",
                "steady",
                RUNTIME_2_0,
                format!("{VIEWER_REQUEST_CODE} ").as_bytes(),
            ),
            changes_the_stage: true,
        },
        Row {
            case: "the configuration gains the association it did not have",
            create: stored("gains_a_store", "steady", RUNTIME_2_0, b"f"),
            write: associating(stored("gains_a_store", "steady", RUNTIME_2_0, b"f")),
            changes_the_stage: true,
        },
        Row {
            case: "the configuration loses the association it had",
            create: associating(stored("loses_a_store", "steady", RUNTIME_2_0, b"f")),
            write: stored("loses_a_store", "steady", RUNTIME_2_0, b"f"),
            changes_the_stage: true,
        },
    ]
}

/// RULE, over the table: a write that changes what the `DEVELOPMENT` stage holds mints a
/// FRESH token (and the token it replaced is a failed precondition from then on), and a write
/// that changes nothing hands back the token the stage already carried — which still
/// satisfies the next write's `If-Match`.
#[tokio::test]
async fn a_write_mints_a_version_token_exactly_when_it_changes_the_stage() {
    let router = emulator();
    let kvs_arn = create_key_value_store(&router, "write_versions_store").await;

    for Row {
        case,
        create,
        write,
        changes_the_stage,
    } in rows(&kvs_arn)
    {
        let stored_etag = seed(&router, &create).await;
        let answer = update_function(&router, &create.name, &write, Some(&stored_etag)).await;
        assert_eq!(
            answer.status, 200,
            "case {case}: expected HTTP 200 from the write, got {} with {}",
            answer.status, answer.raw
        );
        let written_etag = answer.header(UPDATE_ETAG_HEADER).to_string();
        assert!(
            is_version_token(&written_etag),
            "case {case}: expected a version token in the {UPDATE_ETAG_HEADER} header, got \
             {written_etag:?}"
        );
        if changes_the_stage {
            assert_ne!(
                written_etag, stored_etag,
                "case {case}: a write that changes the stage mints a fresh token, got the \
                 stored {stored_etag:?}"
            );
        } else {
            assert_eq!(
                written_etag, stored_etag,
                "case {case}: a write that changes nothing versions nothing, expected the \
                 stored {stored_etag:?}, got {written_etag:?}"
            );
        }
        // Whichever it was, every read of the stage reports the write's own token and what
        // this call stored.
        assert_stored(&router, &write, &written_etag, "after the write").await;

        // And the token the write handed back is the one the NEXT write is held to: the
        // stored token still works where nothing changed, and is a failed precondition where
        // something did.
        let again = update_function(&router, &create.name, &write, Some(&stored_etag)).await;
        let expected = if changes_the_stage { 412 } else { 200 };
        assert_eq!(
            again.status, expected,
            "case {case}: expected HTTP {expected} for the stored token {stored_etag:?} after \
             the write, got {} with {}",
            again.status, again.raw
        );
    }
}

/// RULE, on both stages: a write that changes nothing leaves the token EVERY stage reports —
/// a publish copies the `DEVELOPMENT` token into `LIVE`, so neither moves — while a write
/// that changes the `DEVELOPMENT` stage moves that stage's token alone.
#[tokio::test]
async fn a_write_that_changes_nothing_moves_neither_stages_token() {
    let router = emulator();
    let create = function(
        "a published function written again",
        "published_then_rewritten",
        "the published comment",
        RUNTIME_2_0,
        VIEWER_REQUEST_CODE.as_bytes().to_vec(),
    );
    let created_etag = seed(&router, &create).await;

    let published = publish_function(&router, &create.name, &created_etag).await;
    assert_eq!(
        published.status, 200,
        "the publish must succeed, got {} with {}",
        published.status, published.raw
    );
    let development_before = reported_version(&router, &create.name, FUNCTION_STAGE_DEVELOPMENT)
        .await;
    let live_before = reported_version(&router, &create.name, FUNCTION_STAGE_LIVE).await;

    // The write that stores exactly what is there, twice: a tool restoring a configuration
    // may issue it more than once, and neither call versions anything.
    for attempt in 1..=2 {
        let rewritten = update_function(&router, &create.name, &create, Some(&created_etag)).await;
        assert_eq!(
            rewritten.status, 200,
            "attempt {attempt}: expected HTTP 200 from the unchanged write, got {} with {}",
            rewritten.status, rewritten.raw
        );
        for (stage, before) in [
            (FUNCTION_STAGE_DEVELOPMENT, &development_before),
            (FUNCTION_STAGE_LIVE, &live_before),
        ] {
            let after = reported_version(&router, &create.name, stage).await;
            assert_eq!(
                &after, before,
                "attempt {attempt}: expected the {stage} version {before:?} to stand across a \
                 write that changed nothing, got {after:?}"
            );
        }
    }

    // A write that DOES change the development stage moves that stage's token and leaves the
    // published one, which holds what the publish copied.
    let revised = Create {
        comment: "a changed comment".to_string(),
        ..create.clone()
    };
    let changed = update_function(&router, &create.name, &revised, Some(&created_etag)).await;
    assert_eq!(
        changed.status, 200,
        "expected HTTP 200 from the changing write, got {} with {}",
        changed.status, changed.raw
    );
    let development_after = reported_version(&router, &create.name, FUNCTION_STAGE_DEVELOPMENT)
        .await;
    assert_ne!(
        development_after, development_before,
        "expected the changing write to move the {FUNCTION_STAGE_DEVELOPMENT} version, got \
         {development_after:?}"
    );
    let live_after = reported_version(&router, &create.name, FUNCTION_STAGE_LIVE).await;
    assert_eq!(
        live_after, live_before,
        "expected the {FUNCTION_STAGE_LIVE} version {live_before:?} to stand across a write of \
         the other stage, got {live_after:?}"
    );
}

/// RULE, for a REFUSED write: a write the service does not accept versions nothing either, so
/// the token its caller read is still current and the refusal it is answered next is the
/// decision for its own request.
///
/// The refusal is the published association quota: a configuration naming more key value
/// stores than a function may carry is the modelled `InvalidArgument`, which is decided before
/// anything is written.
#[tokio::test]
async fn a_refused_write_leaves_the_version_the_caller_read() {
    let router = emulator();
    let first = create_key_value_store(&router, "refused_write_store_one").await;
    let second = create_key_value_store(&router, "refused_write_store_two").await;
    let create = Create {
        associations: vec![first.clone()],
        ..function(
            "a function whose write is refused",
            "refused_write",
            "one store",
            RUNTIME_2_0,
            VIEWER_REQUEST_CODE.as_bytes().to_vec(),
        )
    };
    let stored_etag = seed(&router, &create).await;

    let over_quota = Create {
        associations: vec![first.clone(), second],
        ..create.clone()
    };
    for attempt in 1..=2 {
        let refused = update_function(&router, &create.name, &over_quota, Some(&stored_etag)).await;
        assert_eq!(
            refused.status, 400,
            "attempt {attempt}: expected HTTP 400 for a configuration past the association \
             quota, got {} with {}",
            refused.status, refused.raw
        );
        assert_eq!(
            refused.error_code(),
            "InvalidArgument",
            "attempt {attempt}: expected InvalidArgument, got {}",
            refused.raw
        );
        assert_eq!(
            refused.root().find_text("Message").unwrap_or_default(),
            TOO_MANY_KEY_VALUE_STORE_ASSOCIATIONS_MESSAGE,
            "attempt {attempt}: expected the association-quota sentence, got {}",
            refused.raw
        );
        // The refused write stored nothing and spent no token: the version the caller read is
        // still the current one, which is why the SECOND attempt is answered the same refusal
        // rather than a precondition failure.
        assert_stored(&router, &create, &stored_etag, "after the refused write").await;
    }

    // And a write the service DOES accept, under that same token, lands.
    let accepted = update_function(
        &router,
        &create.name,
        &Create {
            comment: "the accepted comment".to_string(),
            ..create.clone()
        },
        Some(&stored_etag),
    )
    .await;
    assert_eq!(
        accepted.status, 200,
        "expected the pre-refusal token to still be a usable precondition, got {} with {}",
        accepted.status, accepted.raw
    );
}

/// RULE, on the OTHER function surface: `UpdateConnectionFunction` versions a stage by the
/// same rule, so a write of exactly what a connection function's `DEVELOPMENT` stage holds
/// hands back the token it already carried and a write that changes a member mints one.
#[tokio::test]
async fn a_connection_function_write_versions_only_a_change() {
    let router = emulator();
    let kvs_arn = key_value_store_arn(&router, "connection_write_versions_store").await;
    let create = crate::connection_function_lifecycle::Create {
        associations: vec![kvs_arn],
        ..creation(
            "connection_versions_nothing",
            "the stored comment",
            RUNTIME_2_0,
            VIEWER_REQUEST_CODE.as_bytes().to_vec(),
        )
    };
    let created = create_connection_function(&router, &create.xml()).await;
    assert_eq!(
        created.status, 201,
        "the connection function must be created, got {} with {}",
        created.status, created.raw
    );
    let id = member(created.root(), "Id", "the created connection function", &created.raw);
    let created_etag = created.header("etag").to_string();

    for attempt in 1..=2 {
        let rewritten = update_connection_function(&router, &id, &create, &created_etag).await;
        assert_eq!(
            rewritten.status, 200,
            "attempt {attempt}: expected HTTP 200 from the unchanged write, got {} with {}",
            rewritten.status, rewritten.raw
        );
        assert_eq!(
            rewritten.header("etag"),
            created_etag,
            "attempt {attempt}: a write that changes nothing versions nothing, expected the \
             stored {created_etag:?}, got {:?}",
            rewritten.header("etag")
        );
        let described = describe_connection_function(&router, &id, None).await;
        assert_eq!(
            described.header("etag"),
            created_etag,
            "attempt {attempt}: expected the describe to report {created_etag:?}, got {:?}",
            described.header("etag")
        );
    }

    let changed = update_connection_function(
        &router,
        &id,
        &crate::connection_function_lifecycle::Create {
            comment: "a changed comment".to_string(),
            ..create.clone()
        },
        &created_etag,
    )
    .await;
    assert_eq!(
        changed.status, 200,
        "expected HTTP 200 from the changing write, got {} with {}",
        changed.status, changed.raw
    );
    assert_ne!(
        changed.header("etag"),
        created_etag,
        "expected a fresh token for a write that changed the comment, got the stored \
         {created_etag:?}"
    );
}

/// The version token `DescribeFunction` reports for `stage` of `name`.
async fn reported_version(router: &MultiServiceRouter, name: &str, stage: &str) -> String {
    let described = describe_function(router, name, Some(stage)).await;
    assert_eq!(
        described.status, 200,
        "expected HTTP 200 from the describe of {stage}, got {} with {}",
        described.status, described.raw
    );
    let reported = described.header("etag").to_string();
    assert!(
        is_version_token(&reported),
        "expected a version token from the describe of {stage}, got {reported:?}"
    );
    reported
}
