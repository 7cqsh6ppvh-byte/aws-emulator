// SPDX-License-Identifier: CC0-1.0

//! WHAT a listing entry of the `/v2/apis…` surface carries, measured against the per-resource
//! read of the same resource.
//!
//! Two rules, each asserted over a TABLE rather than over the one resource that exposed it:
//!
//! 1. `ListApis` "returns only the high level API details. For more detailed information
//!    about an API, use `GetApi`" — so an entry carries NEITHER the API's `eventConfig` nor
//!    the `dns` records of its data plane, and every OTHER member of the entry is the value
//!    `GetApi` answers for that API;
//! 2. `ListChannelNamespaces` "returns only high level details for the channel namespace. To
//!    retrieve code handlers, use `GetChannelNamespace`" — so an entry carries every member
//!    `GetChannelNamespace` answers for that namespace EXCEPT its `codeHandlers`, which the
//!    per-namespace read serves.
//!
//! The rows differ along what each rule generalises over: the API's authorization
//! configuration and how many providers it sets up, whether it carries `ownerContact` and
//! `tags`, how many APIs the account holds, and — for a namespace — whether it carries code
//! handlers, authorization overrides, a handler configuration and tags, and how long the
//! code it holds is.
//!
//! Every assertion goes through the router the production emulator mounts, so these exercise
//! routing, restJson1 (de)serialization, the handlers and the shared engine together.
//!
//! The members `GetApi` serves and a listing holds back are the sibling suite's one
//! declaration of them (`crate::list_apis::READ_ONLY_MEMBERS`), so the two cannot disagree.
//!
//! The harness (`call`, `router`, `Answer`) is the error-contract suite's; the namespace
//! helpers are the channel-namespace suite's.

use serde_json::{json, Value};

use crate::channel_namespaces::{
    create_event_api, create_handler_data_source, create_namespace, get_namespace, handler_config,
    modes,
};
use crate::error_contract::{call, router, Answer};
use crate::list_apis::READ_ONLY_MEMBERS;
use crate::resource_tags::encode_label;

/// `Code`'s published maximum length, the bound on `codeHandlers`
/// (`@length` 1..32768, `smithy_query(query="shape", shape="Code")`).
const CODE_MAX_LEN: usize = 32_768;

/// One API of the listing table: how it is created, and what the create carries beyond the
/// authorization configuration every Event API needs.
struct ApiRow {
    case: &'static str,
    name: &'static str,
    auth_types: &'static [&'static str],
    owner_contact: Option<&'static str>,
    tags: Option<Value>,
}

/// The API table: the rows differ along the authorization types the API sets up, how many of
/// them there are, and whether `ownerContact` and `tags` are present.
fn api_rows() -> Vec<ApiRow> {
    vec![
        ApiRow {
            case: "an api authorized by an api key alone",
            name: "Listing_api_key",
            auth_types: &["API_KEY"],
            owner_contact: None,
            tags: None,
        },
        ApiRow {
            case: "an api authorized by iam, with an owner contact",
            name: "Listing_iam",
            auth_types: &["AWS_IAM"],
            owner_contact: Some("owner@example.com"),
            tags: None,
        },
        ApiRow {
            case: "an api setting up three providers, with tags",
            name: "Listing_three_providers",
            auth_types: &["API_KEY", "AWS_IAM", "OPENID_CONNECT"],
            owner_contact: None,
            tags: Some(json!({"stage": "beta", "owner": "events"})),
        },
    ]
}

/// Create the API `row` describes and answer its `apiId`.
///
/// `ownerContact` is set through the update (`UpdateApi` carries the API's whole
/// configuration, so the providers the create set up are read back and sent as they stand)
/// and the tags through `TagResource`, because the one dimension each adds is a MEMBER of
/// the projection the two calls below compare.
async fn create_api_row(router: &smithy_server_runtime::MultiServiceRouter, row: &ApiRow) -> String {
    let api_id = create_event_api(router, row.name, row.auth_types).await;
    let read = call(router, "GET", &format!("/v2/apis/{api_id}"), None).await;
    assert_eq!(
        read.status, 200,
        "case {:?}: expected GetApi 200, got {read:?}",
        row.case
    );
    if let Some(contact) = row.owner_contact {
        let body = json!({
            "name": row.name,
            "ownerContact": contact,
            "eventConfig": read.body["api"]["eventConfig"].clone(),
        });
        let updated = call(router, "POST", &format!("/v2/apis/{api_id}"), Some(body)).await;
        assert_eq!(
            updated.status, 200,
            "case {:?}: expected UpdateApi 200, got {updated:?}",
            row.case
        );
    }
    if let Some(tags) = &row.tags {
        let arn = read.body["api"]["apiArn"].as_str().unwrap_or_default();
        let tagged = call(
            router,
            "POST",
            &format!("/v1/tags/{}", encode_label(arn)),
            Some(json!({"tags": tags})),
        )
        .await;
        assert_eq!(
            tagged.status, 204,
            "case {:?}: expected TagResource 204, got {tagged:?}",
            row.case
        );
    }
    api_id
}

/// The entry `ListApis` carries for `api_id`, paging until it is found.
async fn listed_api(router: &smithy_server_runtime::MultiServiceRouter, api_id: &str) -> Value {
    let mut token: Option<String> = None;
    loop {
        let path = match &token {
            Some(token) => format!("/v2/apis?nextToken={token}"),
            None => "/v2/apis".to_string(),
        };
        let page: Answer = call(router, "GET", &path, None).await;
        assert_eq!(
            page.status, 200,
            "case the listing of {api_id:?}: expected ListApis 200, got {page:?}"
        );
        let found = page.body["apis"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| entry["apiId"] == json!(api_id))
            .cloned();
        if let Some(found) = found {
            return found;
        }
        token = page.body["nextToken"].as_str().map(str::to_string);
        assert!(
            token.is_some(),
            "case the listing of {api_id:?}: every page was read without finding the api"
        );
    }
}

/// RULE 1: a `ListApis` entry holds back the two members `GetApi` serves, and agrees with
/// `GetApi` about every other member.
#[tokio::test]
async fn a_listed_api_holds_back_the_members_the_read_serves_and_agrees_on_the_rest() {
    let router = router();
    let mut created: Vec<(&'static str, String)> = Vec::new();
    for row in &api_rows() {
        created.push((row.case, create_api_row(&router, row).await));
    }

    for (case, api_id) in &created {
        let read = call(&router, "GET", &format!("/v2/apis/{api_id}"), None).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: expected GetApi 200, got {read:?}"
        );
        let served = read.body["api"].clone();
        // The read serves both of them, so the listing is not holding back a member nobody
        // has: the rule is about WHICH call carries them.
        for member in READ_ONLY_MEMBERS {
            assert!(
                !served[member].is_null(),
                "case {case:?}: expected GetApi to serve {member:?}, got {served}"
            );
        }

        let entry = listed_api(&router, api_id).await;
        for member in READ_ONLY_MEMBERS {
            assert!(
                entry[member].is_null(),
                "case {case:?}: expected the listing to leave {member:?} to GetApi, got {entry}"
            );
        }
        let mut expected = served.clone();
        if let Some(members) = expected.as_object_mut() {
            for member in READ_ONLY_MEMBERS {
                members.remove(*member);
            }
        }
        let mut carried = entry.clone();
        if let Some(members) = carried.as_object_mut() {
            members.retain(|_, value| !value.is_null());
        }
        assert_eq!(
            carried, expected,
            "case {case:?}: expected the entry to be the read's own projection without \
             {READ_ONLY_MEMBERS:?}, got {entry}"
        );
    }
}

/// One namespace of the listing table.
struct NamespaceRow {
    case: &'static str,
    name: &'static str,
    code_handlers: Option<String>,
    publish: Option<&'static [&'static str]>,
    handlers: bool,
    tags: Option<Value>,
}

/// The namespace table: the rows differ along whether the namespace carries code handlers at
/// all, how long that code is (one line, and the model's published maximum), whether it
/// overrides the API's publish authorization, whether it configures a handler integration,
/// and whether it carries tags.
fn namespace_rows() -> Vec<NamespaceRow> {
    vec![
        NamespaceRow {
            case: "a namespace carrying no code at all",
            name: "plain",
            code_handlers: None,
            publish: None,
            handlers: false,
            tags: None,
        },
        NamespaceRow {
            case: "a namespace carrying a one-line handler",
            name: "one-line",
            code_handlers: Some("export function onPublish(ctx) { return ctx.events }".to_string()),
            publish: Some(&["API_KEY"]),
            handlers: false,
            tags: None,
        },
        NamespaceRow {
            case: "a namespace carrying code at the published maximum, tagged",
            name: "longest",
            code_handlers: Some(format!(
                "export const handler = () => null;{}",
                "/".repeat(CODE_MAX_LEN - "export const handler = () => null;".len())
            )),
            publish: None,
            handlers: false,
            tags: Some(json!({"stage": "prod"})),
        },
        NamespaceRow {
            case: "a namespace configuring a handler integration beside its code",
            name: "integrated",
            code_handlers: Some("export function onPublish(ctx) { return ctx.events }".to_string()),
            publish: None,
            handlers: true,
            tags: None,
        },
    ]
}

/// RULE 2: every `ListChannelNamespaces` entry is the body `GetChannelNamespace` answers for
/// the same namespace WITHOUT its `codeHandlers` — the operation "returns only high level
/// details for the channel namespace. To retrieve code handlers, use `GetChannelNamespace`"
/// (`smithy_query(query="doc", shape="ListChannelNamespaces")`).
#[tokio::test]
async fn a_listed_channel_namespace_carries_the_members_the_reader_serves() {
    let router = router();
    let api_id = create_event_api(&router, "Listing_namespaces", &["API_KEY"]).await;
    let data_source = "listingHandlerSource";
    create_handler_data_source(&router, &api_id, data_source).await;

    let rows = namespace_rows();
    for row in &rows {
        let mut body = json!({"name": row.name});
        if let Some(code) = &row.code_handlers {
            body["codeHandlers"] = json!(code);
        }
        if let Some(publish) = row.publish {
            body["publishAuthModes"] = modes(publish);
        }
        if row.handlers {
            body["handlerConfigs"] =
                json!({"onPublish": handler_config("CODE", data_source, None)});
        }
        if let Some(tags) = &row.tags {
            body["tags"] = tags.clone();
        }
        let created = create_namespace(&router, &api_id, body).await;
        assert_eq!(
            created.status, 200,
            "case {:?}: expected CreateChannelNamespace 200, got {created:?}",
            row.case
        );
    }

    let listed: Answer = call(
        &router,
        "GET",
        &format!("/v2/apis/{api_id}/channelNamespaces"),
        None,
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "case the listing: expected ListChannelNamespaces 200, got {listed:?}"
    );
    let entries = listed.body["channelNamespaces"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        entries.len(),
        rows.len(),
        "case the listing: expected one entry per namespace, got {listed:?}"
    );

    for row in &rows {
        let entry = entries
            .iter()
            .find(|entry| entry["name"] == json!(row.name))
            .cloned()
            .unwrap_or(Value::Null);
        assert!(
            entry.get("codeHandlers").is_none(),
            "case {:?}: expected the entry to hold back the namespace's code handlers, got \
             {entry}",
            row.case
        );
        let read = get_namespace(&router, &api_id, row.name).await;
        assert_eq!(
            read.status, 200,
            "case {:?}: expected GetChannelNamespace 200, got {read:?}",
            row.case
        );
        assert_eq!(
            read.body["channelNamespace"]["codeHandlers"].as_str(),
            row.code_handlers.as_deref(),
            "case {:?}: expected the read to serve the namespace's code handlers, got {read:?}",
            row.case
        );
        // Every OTHER member agrees between the two calls, because both project the one
        // stored namespace: the read's body without its code handlers IS the entry.
        let mut served = read.body["channelNamespace"].clone();
        if let Some(members) = served.as_object_mut() {
            members.remove("codeHandlers");
        }
        assert_eq!(
            served, entry,
            "case {:?}: expected the entry to be the read without its code handlers, got \
             {read:?} and {entry}",
            row.case
        );
    }
}
