// SPDX-License-Identifier: CC0-1.0

//! Which namespace a change stamps, and which readers report the stamp, end to end over
//! HTTP.
//!
//! RULE under test: `lastModified` is WHEN THAT ONE RECORD LAST CHANGED, so a successful
//! update leaves the namespace it addressed reporting strictly later than before —
//! through EVERY reader of that record, the update's own answer, the single read and the
//! listing alike — while `created` and every other namespace's stamps stay exactly where
//! they were.
//!
//! A caller uses the member as the resource's change marker: it compares the stamp its
//! copy carries with the stamp a read answers to decide whether the service's copy has
//! moved on. That only works if the stamp is a property of the RECORD rather than of the
//! call that happened to report it — one reader answering a stale stamp is the same defect
//! as the update never writing one, and a stamp that moves on a namespace nobody changed
//! invalidates a copy that is still current.
//!
//! The table spans what the rule generalises over: which settable member the update
//! carries (one authorization override, both, the code handlers, a handler configuration,
//! nothing at all), whether the value it writes differs from the stored one, and how many
//! changes the namespace has already been through. The unchanged records it is checked
//! against span the other namespace of the same `Api` and a namespace of the SAME NAME
//! under another `Api`. Every call goes through the router the production emulator mounts,
//! back to back, so the rows fall inside the same second of the serving clock and nothing
//! here waits for a clock to move.
//!
//! The harness (`call`, `router`, `Answer`) is the error-contract suite's, and the
//! namespace helpers are the channel-namespace suite's.

use serde_json::{json, Value};

use crate::channel_namespaces::{
    create_event_api, create_handler_data_source, create_namespace, get_namespace, handler_config,
    modes, AUTHENTICATION_TYPES,
};
use crate::error_contract::{call, router, Answer};

/// The namespace every row of the table below updates, and the one beside it that no row
/// touches.
const TARGET: &str = "orders";
const SIBLING: &str = "audit";

/// The whole listing of one API's channel namespaces.
async fn list_namespaces(
    router: &smithy_server_runtime::MultiServiceRouter,
    api_id: &str,
) -> Answer {
    call(
        router,
        "GET",
        &format!("/v2/apis/{api_id}/channelNamespaces"),
        None,
    )
    .await
}

/// The listed namespace named `name`, as the listing reports it.
fn listed(case: &str, listing: &Answer, name: &str) -> Value {
    listing.body["channelNamespaces"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no channelNamespaces array in {listing:?}"))
        .iter()
        .find(|namespace| namespace["name"] == json!(name))
        .unwrap_or_else(|| panic!("case {case:?}: no namespace {name:?} listed in {listing:?}"))
        .clone()
}

/// The `created` and `lastModified` members of one reported namespace, as the response
/// carries them: epoch seconds.
fn stamps(case: &str, namespace: &Value) -> (f64, f64) {
    let member = |member: &str| {
        namespace[member]
            .as_f64()
            .unwrap_or_else(|| panic!("case {case:?}: no numeric {member} in {namespace}"))
    };
    (member("created"), member("lastModified"))
}

/// One row of the update table: what it exercises and the `UpdateChannelNamespace` body it
/// sends.
struct Row {
    label: &'static str,
    body: Value,
}

/// RULE: a change stamps the record, so every reader of the updated namespace answers the
/// advanced stamp and no other namespace's stamps move.
#[tokio::test]
async fn a_change_stamps_one_record_and_every_reader_reports_it() {
    let router = router();
    let api_id = create_event_api(&router, "Events_stamp_readers", AUTHENTICATION_TYPES).await;
    // The data source a handler integration below names, created under the API.
    create_handler_data_source(&router, &api_id, "orders_table").await;
    // A second API holding a namespace of the SAME NAME: a namespace is addressed under
    // its own `Api`, so changing one cannot be a change to the other.
    let other_api_id =
        create_event_api(&router, "Events_stamp_bystander", AUTHENTICATION_TYPES).await;

    let mut seeded = Vec::new();
    for (api, name) in [
        (&api_id, TARGET),
        (&api_id, SIBLING),
        (&other_api_id, TARGET),
    ] {
        let case = format!("seed {name:?} under {api}");
        let created = create_namespace(
            &router,
            api,
            json!({
                "name": name,
                "publishAuthModes": modes(&["API_KEY"]),
                "codeHandlers": "export const seeded = 1",
                "tags": {"team": "events"},
            }),
        )
        .await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: expected CreateChannelNamespace 200, got {created:?}"
        );
        seeded.push(created.body["channelNamespace"].clone());
    }
    let stored = seeded[0].clone();
    let sibling = seeded[1].clone();
    let bystander = seeded[2].clone();

    // A namespace nothing has changed yet was last changed when it was created.
    let (created_at, mut previous) = stamps("seed the namespace", &stored);
    assert_eq!(
        previous, created_at,
        "case {:?}: an unchanged namespace was last changed at its creation, got {stored:?}",
        "seed the namespace"
    );

    // Rows differ along which member the update carries, whether it writes a new value or
    // the stored one again, and how many updates the namespace has already been through.
    let rows = vec![
        Row {
            label: "one authorization override",
            body: json!({"subscribeAuthModes": modes(&["AWS_IAM"])}),
        },
        Row {
            label: "both authorization overrides",
            body: json!({
                "publishAuthModes": modes(&["OPENID_CONNECT"]),
                "subscribeAuthModes": modes(&["AWS_LAMBDA", "AMAZON_COGNITO_USER_POOLS"]),
            }),
        },
        Row {
            label: "new code handlers",
            body: json!({"codeHandlers": "export const replaced = 2"}),
        },
        Row {
            label: "the same code handlers again",
            body: json!({"codeHandlers": "export const replaced = 2"}),
        },
        Row {
            label: "a handler configuration",
            body: json!({
                "handlerConfigs": {
                    "onSubscribe": handler_config("CODE", "orders_table", None),
                },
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
            &format!("/v2/apis/{api_id}/channelNamespaces/{TARGET}"),
            Some(row.body.clone()),
        )
        .await;
        assert_eq!(
            updated.status, 200,
            "case {case:?}: expected UpdateChannelNamespace 200, got {updated:?}"
        );
        let namespace = updated.body["channelNamespace"].clone();

        let (created_again, last_modified) = stamps(case, &namespace);
        assert!(
            last_modified > previous,
            "case {case:?}: expected lastModified to advance past {previous}, got \
             {last_modified}"
        );
        assert_eq!(
            created_again, created_at,
            "case {case:?}: expected created to survive the update, got {created_again}"
        );

        // The single reader answers the record the update wrote, stamps included.
        let read = get_namespace(&router, &api_id, TARGET).await;
        assert_eq!(
            read.body["channelNamespace"], namespace,
            "case {case:?}: expected the read to answer the updated namespace, got {read:?}"
        );

        // So does the listing, which reports the same record the reader serves — minus the
        // namespace's own `codeHandlers`, the one member the listing leaves to that reader.
        let listing = list_namespaces(&router, &api_id).await;
        assert_eq!(
            listing.status, 200,
            "case {case:?}: expected ListChannelNamespaces 200, got {listing:?}"
        );
        let listed_target = listed(case, &listing, TARGET);
        assert_eq!(
            stamps(case, &listed_target),
            (created_at, last_modified),
            "case {case:?}: expected the listing to report the stamps the update wrote, got \
             {listed_target:?}"
        );
        let mut expected_entry = namespace.clone();
        if let Some(members) = expected_entry.as_object_mut() {
            members.remove("codeHandlers");
        }
        assert_eq!(
            listed_target, expected_entry,
            "case {case:?}: expected the listing to report the updated namespace without its \
             code handlers, got {listed_target:?}"
        );

        // A namespace this call did not address was not changed by it: neither the one
        // beside it under the same API, nor the one of the same name under another.
        for (label, api, name, unchanged) in [
            ("the namespace beside it", &api_id, SIBLING, &sibling),
            (
                "the same name under another API",
                &other_api_id,
                TARGET,
                &bystander,
            ),
        ] {
            let case = format!("{case}, {label}");
            let read = get_namespace(&router, api, name).await;
            let still = read.body["channelNamespace"].clone();
            assert_eq!(
                &still, unchanged,
                "case {case:?}: expected an unaddressed namespace to be untouched, got \
                 {still:?}"
            );
            let listing = list_namespaces(&router, api).await;
            let listed_unchanged = listed(&case, &listing, name);
            assert_eq!(
                stamps(&case, &listed_unchanged),
                stamps(&case, unchanged),
                "case {case:?}: expected the listing to report the unchanged stamps, got \
                 {listed_unchanged:?}"
            );
        }

        previous = last_modified;
    }
}
