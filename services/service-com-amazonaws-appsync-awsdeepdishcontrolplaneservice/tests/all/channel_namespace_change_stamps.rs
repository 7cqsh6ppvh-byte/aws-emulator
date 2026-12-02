// SPDX-License-Identifier: CC0-1.0

//! What a channel namespace's `lastModified` reports, end to end over HTTP.
//!
//! RULE under test: `lastModified` is WHEN THE RECORD LAST CHANGED, so every call that
//! changes a namespace leaves it reporting strictly later than it did before that call,
//! however little time has passed since the namespace was created or last updated — while
//! `created` and the rest of the namespace's identity stay as they were, and the reader
//! answers the same stamps as the update that set them.
//!
//! That is what makes the member usable at all: a caller holding a copy of the namespace
//! compares its `lastModified` with the one a read answers to tell whether the service's
//! copy has moved on. Two updates served inside one second must therefore not answer one
//! stamp twice.
//!
//! The table spans what the rule generalises over: which settable member the update
//! carries (the code handlers, the two authorization overrides, the handler
//! configurations, nothing at all), whether the value it writes differs from the stored
//! one or repeats it, and how many changes the namespace has already been through. Every
//! call goes through the router the production emulator mounts, back to back, so the rows
//! fall inside the same second of the serving clock and nothing here waits for a clock to
//! move.
//!
//! The harness (`call`, `router`, `Answer`) is the error-contract suite's, and the
//! namespace helpers are the channel-namespace suite's.

use serde_json::{json, Value};

use crate::channel_namespaces::{
    create_event_api, create_handler_data_source, create_namespace, get_namespace, handler_config,
    modes, AUTHENTICATION_TYPES,
};
use crate::error_contract::{call, router};

/// The namespace every row of the table below updates.
const NAMESPACE: &str = "stamped";

/// One epoch-seconds member of a namespace, as the response carries it.
fn stamp(case: &str, namespace: &Value, member: &str) -> f64 {
    namespace[member]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: no numeric {member} in {namespace}"))
}

/// One row of the update table: what it exercises and the `UpdateChannelNamespace` body it
/// sends.
struct Row {
    label: &'static str,
    body: Value,
}

/// RULE: every update advances the namespace's `lastModified` strictly past the stamp the
/// record carried before it, and leaves `created` and the namespace's identity alone.
#[tokio::test]
async fn every_update_advances_the_namespaces_last_modified() {
    let router = router();
    let api_id = create_event_api(&router, "Events_stamps", AUTHENTICATION_TYPES).await;
    // The data source the handler integrations below name, created under the API.
    create_handler_data_source(&router, &api_id, "orders_table").await;

    let created = create_namespace(
        &router,
        &api_id,
        json!({
            "name": NAMESPACE,
            "publishAuthModes": modes(&["API_KEY"]),
            "codeHandlers": "export const original = 1",
            "tags": {"team": "events"},
        }),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case seed the namespace: expected 200, got {created:?}"
    );
    let stored = created.body["channelNamespace"].clone();

    // A namespace nothing has changed yet was last changed when it was created, which is
    // the stamp the first update has to advance past.
    let created_at = stamp("seed the namespace", &stored, "created");
    let mut previous = stamp("seed the namespace", &stored, "lastModified");
    assert_eq!(
        previous, created_at,
        "case {:?}: an unchanged namespace was last changed at its creation, got {stored:?}",
        "seed the namespace"
    );

    // Rows differ along which member the update carries, whether it writes a new value or
    // the stored one again, and how many updates the namespace has already been through.
    let rows = vec![
        Row {
            label: "new code handlers",
            body: json!({"codeHandlers": "export const replaced = 2"}),
        },
        Row {
            label: "the same code handlers again",
            body: json!({"codeHandlers": "export const replaced = 2"}),
        },
        Row {
            label: "both authorization overrides",
            body: json!({
                "publishAuthModes": modes(&["OPENID_CONNECT"]),
                "subscribeAuthModes": modes(&["AWS_LAMBDA", "AMAZON_COGNITO_USER_POOLS"]),
            }),
        },
        Row {
            label: "a handler configuration",
            body: json!({
                "handlerConfigs": {"onPublish": handler_config("CODE", "orders_table", None)},
            }),
        },
        Row {
            label: "an update that carries nothing",
            body: json!({}),
        },
    ];

    for row in rows {
        let case = row.label;
        let updated = call(
            &router,
            "POST",
            &format!("/v2/apis/{api_id}/channelNamespaces/{NAMESPACE}"),
            Some(row.body.clone()),
        )
        .await;
        assert_eq!(
            updated.status, 200,
            "case {case:?}: expected UpdateChannelNamespace 200, got {updated:?}"
        );
        let namespace = updated.body["channelNamespace"].clone();

        let last_modified = stamp(case, &namespace, "lastModified");
        assert!(
            last_modified > previous,
            "case {case:?}: expected lastModified to advance past {previous}, got \
             {last_modified}"
        );
        assert!(
            last_modified > created_at,
            "case {case:?}: expected a changed namespace to report lastModified after its \
             creation at {created_at}, got {last_modified}"
        );
        assert_eq!(
            stamp(case, &namespace, "created"),
            created_at,
            "case {case:?}: expected created to survive the update, got {namespace:?}"
        );
        for member in ["apiId", "name", "channelNamespaceArn", "tags"] {
            assert_eq!(
                namespace[member], stored[member],
                "case {case:?}: expected {member} to survive the update, got {namespace:?}"
            );
        }

        // The stamp is the record's, not the answer's: the reader reports the same one,
        // every time it is asked.
        for read_again in 0..2 {
            let read = get_namespace(&router, &api_id, NAMESPACE).await;
            assert_eq!(
                read.body["channelNamespace"], namespace,
                "case {case:?}: read {read_again} must answer the updated namespace, got \
                 {read:?}"
            );
        }

        previous = last_modified;
    }
}
