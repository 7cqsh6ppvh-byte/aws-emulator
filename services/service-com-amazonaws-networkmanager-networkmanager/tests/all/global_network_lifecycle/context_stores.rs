// SPDX-License-Identifier: CC0-1.0

//! End-to-end coverage of the CONTEXT STORE slice (`CreateContextStore`, `GetContextStore`,
//! `UpdateContextStore`, `DeleteContextStore`, `ListContextStores`, `AssociateContextStore`,
//! `DisassociateContextStore`, `GetContextStoreAssociation`, `ListContextStoreAssociations`,
//! `ListContexts`, `ListContextChanges`, `GetContextVersion`), driven over HTTP.
//!
//! Every call goes through the real `MultiServiceRouter`, so the restJson1 routes and the
//! label and query bindings are exercised as a client hits them. Nothing reaches into
//! `crate::state`: a store, an association and a context entry are only ever observed through
//! the operations.
//!
//! The harness is the one `crate::global_network_lifecycle` defines — one shared engine, this
//! service, the production dispatch.

use std::future::Future;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use service_com_amazonaws_networkmanager_networkmanager::state::{
    ASSOCIATION_STATE_ASSOCIATED, ASSOCIATION_STATE_ASSOCIATING,
    ASSOCIATION_STATE_DISASSOCIATING, CONTEXT_ATTACHMENT_TYPE_PEERING,
    CONTEXT_CHANGE_ADDED, CONTEXT_CHANGE_REMOVED, CONTEXT_STORE_ASSOCIATION_KIND,
    CONTEXT_STORE_KIND, CONTEXT_TYPE_ATTACHMENT, FIELD_CONTEXT_STORE_ID,
    FIELD_FROM_VERSION_ID, FIELD_GLOBAL_NETWORK_ID, FIELD_TRANSIT_GATEWAY_ARN,
    MAX_CONTEXT_STORES_PER_GLOBAL_NETWORK, STATE_AVAILABLE, STATE_DELETING, STATE_PENDING,
    STATE_UPDATING,
};

use crate::attachment_lifecycle::core_network_at;
use crate::global_network_lifecycle::{error_code, expected_arn, is_minted_id, Emulator};
use crate::resource_tagging::{escape, list_tags, tag};
use crate::transit_gateway_peering::create_peering;
use crate::transit_gateway_registration_lifecycle::register;

/// How long a wait for a transition the clock owes may take before the suite gives up, and
/// how long it waits between looks.
///
/// Every wait here is on a CONDITION — a created store or association reaching the state the
/// clock owes it — so the suite looks again until that state holds rather than sleeping for a
/// span: the deadline is generous, so a loaded or a faster host changes nothing about what is
/// asserted.
const DEADLINE: Duration = Duration::from_secs(60);
/// See [`DEADLINE`].
const LOOK_AGAIN: Duration = Duration::from_millis(20);

/// The Region the core network of the fixture below configures an edge in, and so the Region
/// of the transit gateways it peers with.
const EDGE: &str = "us-west-2";

/// Look again until `holds` answers true, or [`DEADLINE`] passes.
async fn poll_until<Look, Held>(what: &str, mut holds: Look)
where
    Look: FnMut() -> Held,
    Held: Future<Output = bool>,
{
    let started = Instant::now();
    loop {
        if holds().await {
            return;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "case {what:?}: the condition did not hold within {DEADLINE:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// `CreateContextStore` in `global_network` with the request body `body`.
async fn create(emulator: &Emulator, global_network: &str, body: Value) -> (u16, Value) {
    emulator
        .post(&format!("/global-networks/{global_network}/context-stores"), body)
        .await
}

/// `GetContextStore`.
async fn get(emulator: &Emulator, id: &str) -> (u16, Value) {
    emulator.get(&format!("/context-stores/{id}")).await
}

/// `UpdateContextStore`.
async fn update(emulator: &Emulator, id: &str, body: Value) -> (u16, Value) {
    emulator.patch(&format!("/context-stores/{id}"), body).await
}

/// `DeleteContextStore`.
async fn delete(emulator: &Emulator, id: &str) -> (u16, Value) {
    emulator.delete(&format!("/context-stores/{id}")).await
}

/// `ListContextStores` with `query` appended to the URI.
async fn list_stores(emulator: &Emulator, query: &str) -> (u16, Value) {
    let uri = if query.is_empty() {
        "/context-stores".to_string()
    } else {
        format!("/context-stores?{query}")
    };
    emulator.get(&uri).await
}

/// `AssociateContextStore`.
async fn associate(emulator: &Emulator, id: &str, body: Value) -> (u16, Value) {
    emulator
        .post(&format!("/context-stores/{id}/associations"), body)
        .await
}

/// `DisassociateContextStore`. The gateway ARN travels in a NON-greedy `@httpLabel`, so a
/// client sends its `:` and `/` percent-encoded.
async fn disassociate(emulator: &Emulator, id: &str, arn: &str) -> (u16, Value) {
    emulator
        .delete(&format!("/context-stores/{id}/associations/{}", escape(arn)))
        .await
}

/// `GetContextStoreAssociation`.
async fn get_association(emulator: &Emulator, id: &str, arn: &str) -> (u16, Value) {
    emulator
        .get(&format!("/context-stores/{id}/associations/{}", escape(arn)))
        .await
}

/// `ListContextStoreAssociations`.
async fn list_associations(emulator: &Emulator, id: &str) -> (u16, Value) {
    emulator
        .get(&format!("/context-stores/{id}/associations"))
        .await
}

/// `ListContexts`.
async fn list_contexts(emulator: &Emulator, id: &str) -> (u16, Value) {
    emulator.get(&format!("/context-stores/{id}/contexts")).await
}

/// `GetContextVersion`.
async fn get_version(emulator: &Emulator, id: &str) -> (u16, Value) {
    emulator
        .get(&format!("/context-stores/{id}/context-version"))
        .await
}

/// `ListContextChanges` from the version `from`.
async fn list_changes(emulator: &Emulator, id: &str, from: &str) -> (u16, Value) {
    emulator
        .get(&format!(
            "/context-stores/{id}/context-changes?fromVersionId={}",
            escape(from)
        ))
        .await
}

/// The `ContextStore` of a create, read or update answer.
fn store_of(case: &str, body: &Value) -> Value {
    let store = body["ContextStore"].clone();
    assert!(
        store.is_object(),
        "case {case:?}: the answer must carry a ContextStore, got {body}"
    );
    store
}

/// The `ContextStoreId` of a create answer.
fn id_of(case: &str, body: &Value) -> String {
    store_of(case, body)["ContextStoreId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no ContextStore.ContextStoreId in {body}"))
        .to_string()
}

/// The state a store, read back now, reports.
async fn state_now(emulator: &Emulator, case: &str, id: &str) -> String {
    let (status, body) = get(emulator, id).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetContextStore expected 200, got {status} with {body}"
    );
    store_of(case, &body)["State"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no State in {body}"))
        .to_string()
}

/// Wait until the store `id` is `AVAILABLE`.
async fn await_available(emulator: &Emulator, case: &str, id: &str) {
    poll_until(case, || async {
        state_now(emulator, case, id).await == STATE_AVAILABLE
    })
    .await;
}

/// A transit gateway ARN in [`EDGE`], as the modelled EC2 ARN skeleton spells one; `index`
/// keeps the gateways of two rows apart.
fn gateway_arn(index: usize) -> String {
    crate::transit_gateway_peering::transit_gateway_arn(
        "aws",
        EDGE,
        &crate::transit_gateway_peering::own_account(),
        index,
        8,
    )
}

/// One row of the context-store table: what one `CreateContextStore` asks for.
struct StoreCase {
    /// Names the case in every assertion message.
    name: &'static str,
    /// The `Description` the create carries, or `None` for no member at all.
    description: Option<String>,
    /// The tags the create carries, as key/value pairs.
    tags: Vec<(&'static str, &'static str)>,
    /// The description an update then asks for, or `None` to leave it alone.
    updated: Option<String>,
}

/// The accepted forms, spanning what the rule generalises over: the description from absent
/// through empty to the longest the modelled `ConstrainedString` admits (len 0..256), with no
/// tags, one tag and several, and an update that changes the description, empties it, or asks
/// for the description already stored.
fn store_cases() -> Vec<StoreCase> {
    vec![
        StoreCase {
            name: "no description and no tags",
            description: None,
            tags: Vec::new(),
            updated: Some("described later".to_string()),
        },
        StoreCase {
            name: "an empty description and one tag",
            description: Some(String::new()),
            tags: vec![("Name", "contexts")],
            updated: Some("no longer empty".to_string()),
        },
        StoreCase {
            name: "the longest description the model admits and several tags",
            description: Some("d".repeat(256)),
            tags: vec![("Name", "contexts"), ("Team", "network"), ("Env", "test")],
            updated: Some(String::new()),
        },
        StoreCase {
            name: "a description the update asks for again",
            description: Some("unchanged".to_string()),
            tags: vec![("Name", "same")],
            updated: Some("unchanged".to_string()),
        },
        StoreCase {
            name: "an update that names no description",
            description: Some("kept".to_string()),
            tags: Vec::new(),
            updated: None,
        },
    ]
}

/// The `CreateContextStore` body the row `case` asks for.
fn request_of(case: &StoreCase) -> Value {
    let mut body = json!({});
    let object = body
        .as_object_mut()
        .unwrap_or_else(|| panic!("case {:?}: the request body must be an object", case.name));
    if let Some(description) = case.description.as_deref() {
        object.insert("Description".to_string(), json!(description));
    }
    if !case.tags.is_empty() {
        let tags: Vec<Value> = case
            .tags
            .iter()
            .map(|(key, value)| tag(key, value))
            .collect();
        object.insert("Tags".to_string(), json!(tags));
    }
    body
}

#[tokio::test]
async fn a_context_store_is_created_read_updated_and_deleted_for_every_accepted_form() {
    let emulator = Emulator::new();
    let network = emulator.create_global_network("context-stores").await;

    for case in store_cases() {
        let StoreCase {
            name,
            description,
            tags,
            updated,
        } = case;
        let requested = request_of(&StoreCase {
            name,
            description: description.clone(),
            tags: tags.clone(),
            updated: updated.clone(),
        });

        let (status, created) = create(&emulator, &network, requested).await;
        assert_eq!(
            status, 200,
            "case {name:?}: CreateContextStore expected 200, got {status} with {created}"
        );
        let store = store_of(name, &created);
        let id = id_of(name, &created);
        assert!(
            is_minted_id(&id, CONTEXT_STORE_KIND),
            "case {name:?}: the minted id must read context-store-<17 hex digits>, got {id}"
        );
        assert_eq!(
            (
                store["GlobalNetworkId"].as_str(),
                store["ContextStoreArn"].as_str(),
                store["Description"].as_str(),
                store["State"].as_str(),
            ),
            (
                Some(network.as_str()),
                Some(expected_arn(CONTEXT_STORE_KIND, &id).as_str()),
                description.as_deref(),
                // "The context store is in the PENDING state when it's created, and changes
                // to AVAILABLE when it's ready to use."
                Some(STATE_PENDING),
            ),
            "case {name:?}: the create must report the store it stored, got {created}"
        );
        assert!(
            store["CreatedAt"].as_f64().is_some(),
            "case {name:?}: the create must report when the store was created, got {created}"
        );

        // The create is observable through the reader: the record it stored is what a later
        // call answers, state apart.
        let (status, read) = get(&emulator, &id).await;
        assert_eq!(
            status, 200,
            "case {name:?}: GetContextStore expected 200, got {status} with {read}"
        );
        let mut reported = store_of(name, &read);
        let mut expected = store.clone();
        reported["State"] = json!(null);
        expected["State"] = json!(null);
        assert_eq!(
            reported, expected,
            "case {name:?}: the reader must answer the stored store, got {read}"
        );

        // The tags the create carried are the resource's own, reachable through the shared
        // tag reader under the ARN the store reports.
        let arn = expected_arn(CONTEXT_STORE_KIND, &id);
        let (status, listed) = list_tags(&emulator, &arn).await;
        assert_eq!(
            status, 200,
            "case {name:?}: ListTagsForResource expected 200, got {status} with {listed}"
        );
        let mut reported_tags: Vec<(String, String)> = listed
            .as_array()
            .unwrap_or_else(|| panic!("case {name:?}: no tag list in {listed}"))
            .iter()
            .map(|entry| {
                (
                    entry["Key"].as_str().unwrap_or_default().to_string(),
                    entry["Value"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        reported_tags.sort();
        let mut asked: Vec<(String, String)> = tags
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
        asked.sort();
        assert_eq!(
            reported_tags, asked,
            "case {name:?}: the store must carry the tags its create asked for, got {listed}"
        );

        // The transition is owed by the clock, not by the read: the suite looks again until
        // the store is AVAILABLE rather than timing it.
        await_available(&emulator, name, &id).await;

        let update_body = match updated.as_deref() {
            Some(description) => json!({ "Description": description }),
            None => json!({}),
        };
        let (status, changed) = update(&emulator, &id, update_body).await;
        assert_eq!(
            status, 200,
            "case {name:?}: UpdateContextStore expected 200, got {status} with {changed}"
        );
        let after = store_of(name, &changed);
        let expected_description = updated.clone().or_else(|| description.clone());
        assert_eq!(
            after["Description"].as_str(),
            expected_description.as_deref(),
            "case {name:?}: the update must report the description it left, got {changed}"
        );
        // A change leaves the store UPDATING until the transition the clock owes falls due;
        // an update that asks for what is stored, or for nothing, is no change and leaves it
        // AVAILABLE.
        let changes_anything = updated.is_some() && updated != description;
        assert_eq!(
            after["State"].as_str(),
            Some(if changes_anything {
                STATE_UPDATING
            } else {
                STATE_AVAILABLE
            }),
            "case {name:?}: the update must report the state the change owes, got {changed}"
        );
        await_available(&emulator, name, &id).await;
        assert_eq!(
            store_of(name, &get(&emulator, &id).await.1)["Description"].as_str(),
            expected_description.as_deref(),
            "case {name:?}: the description the update wrote must survive the read"
        );

        // The delete reports the record it removed as DELETING, and a second call no longer
        // finds it: exactly one store was ever stored for this row.
        let (status, removed) = delete(&emulator, &id).await;
        assert_eq!(
            status, 200,
            "case {name:?}: DeleteContextStore expected 200, got {status} with {removed}"
        );
        assert_eq!(
            (
                store_of(name, &removed)["ContextStoreId"].as_str(),
                store_of(name, &removed)["State"].as_str()
            ),
            (Some(id.as_str()), Some(STATE_DELETING)),
            "case {name:?}: the delete must report the store it removed, got {removed}"
        );
        let (status, gone) = get(&emulator, &id).await;
        assert_eq!(
            status, 404,
            "case {name:?}: GetContextStore after the delete expected 404, got {status} with {gone}"
        );
        assert_eq!(
            (
                error_code(&gone),
                gone["ResourceType"].as_str(),
                gone["ResourceId"].as_str()
            ),
            (
                "ResourceNotFoundException",
                Some(CONTEXT_STORE_KIND),
                Some(id.as_str())
            ),
            "case {name:?}: the refusal must name the store as the missing resource, got {gone}"
        );
    }
}

#[tokio::test]
async fn the_listing_reports_the_stores_of_the_global_network_it_names_one_page_at_a_time() {
    let emulator = Emulator::new();
    let first = emulator.create_global_network("first").await;
    let second = emulator.create_global_network("second").await;

    // Three stores in one global network and one in another: the listing scoped to a global
    // network reports that network's stores and no other's, and the unscoped listing reports
    // every one.
    let mut in_first: Vec<String> = Vec::new();
    for index in 0..3 {
        let (status, created) = create(
            &emulator,
            &first,
            json!({ "Description": format!("first-{index}") }),
        )
        .await;
        assert_eq!(
            status, 200,
            "the stores of the first global network: expected 200, got {status} with {created}"
        );
        in_first.push(id_of("first", &created));
    }
    let (status, created) = create(&emulator, &second, json!({})).await;
    assert_eq!(
        status, 200,
        "the store of the second global network: expected 200, got {status} with {created}"
    );
    let in_second = id_of("second", &created);

    let ids_of = |body: &Value| -> Vec<String> {
        body["ContextStores"]
            .as_array()
            .unwrap_or_else(|| panic!("no ContextStores in {body}"))
            .iter()
            .map(|store| {
                store["ContextStoreId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect()
    };

    for (case, query, expected) in [
        ("every store", String::new(), {
            let mut all = in_first.clone();
            all.push(in_second.clone());
            all.sort();
            all
        }),
        (
            "the first global network",
            format!("globalNetworkId={first}"),
            in_first.clone(),
        ),
        (
            "the second global network",
            format!("globalNetworkId={second}"),
            vec![in_second.clone()],
        ),
        // The empty string names no global network, so it selects nothing away: the reading
        // this service gives every optional reference.
        ("an empty selector", "globalNetworkId=".to_string(), {
            let mut all = in_first.clone();
            all.push(in_second.clone());
            all.sort();
            all
        }),
    ] {
        let (status, body) = list_stores(&emulator, &query).await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListContextStores expected 200, got {status} with {body}"
        );
        assert_eq!(
            ids_of(&body),
            expected,
            "case {case:?}: the listing must report the stores of its scope, got {body}"
        );
        assert!(
            body["NextToken"].is_null(),
            "case {case:?}: a single page carries no token, got {body}"
        );
    }

    // One store per page: following the tokens walks every store of the global network
    // exactly once, and the last page carries no token.
    let mut walked: Vec<String> = Vec::new();
    let mut query = format!("globalNetworkId={first}&maxResults=1");
    loop {
        let (status, page) = list_stores(&emulator, &query).await;
        assert_eq!(
            status, 200,
            "the paged listing: expected 200, got {status} with {page}"
        );
        walked.extend(ids_of(&page));
        match page["NextToken"].as_str() {
            Some(token) => {
                query = format!(
                    "globalNetworkId={first}&maxResults=1&nextToken={}",
                    escape(token)
                );
            }
            None => break,
        }
    }
    assert_eq!(
        walked, in_first,
        "following the tokens must walk every store of the global network exactly once"
    );

    // A token no listing of this service minted names no position in it.
    let (status, refused) = list_stores(&emulator, "nextToken=not-a-token").await;
    assert_eq!(
        status, 400,
        "an unminted token: expected 400, got {status} with {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "ValidationException",
        "an unminted token must be refused on the member, got {refused}"
    );

    // A global network that names nothing stored is not found, rather than answered with an
    // empty page that would not say which was missing.
    let (status, refused) = list_stores(&emulator, "globalNetworkId=global-network-0000000badf00d")
        .await;
    assert_eq!(
        status, 404,
        "an unknown global network: expected 404, got {status} with {refused}"
    );
}

/// The fixture the association and context tests stand on: a global network, its core network
/// with an edge in [`EDGE`], a context store in it, and the transit gateways to observe.
struct Fixture {
    network: String,
    core_network: String,
    store: String,
}

/// Build [`Fixture`]: a core network at [`EDGE`] and an `AVAILABLE` context store in the same
/// global network.
async fn fixture(emulator: &Emulator, name: &str) -> Fixture {
    let (network, core_network) = core_network_at(emulator, name, &[EDGE]).await;
    let (status, created) = create(emulator, &network, json!({ "Description": name })).await;
    assert_eq!(
        status, 200,
        "case {name:?}: CreateContextStore expected 200, got {status} with {created}"
    );
    let store = id_of(name, &created);
    await_available(emulator, name, &store).await;
    Fixture {
        network,
        core_network,
        store,
    }
}

/// Register `arn` with `network` and peer it with `core_network`, answering the id of the
/// attachment the peering leaves on the gateway — the resource a context entry of the store
/// describes.
async fn peer(emulator: &Emulator, case: &str, fixture: &Fixture, arn: &str) -> String {
    let (status, registered) = register(emulator, &fixture.network, arn).await;
    assert_eq!(
        status, 200,
        "case {case:?}: RegisterTransitGateway expected 200, got {status} with {registered}"
    );
    let (status, peering) = create_peering(
        emulator,
        json!({ "CoreNetworkId": fixture.core_network, "TransitGatewayArn": arn }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateTransitGatewayPeering expected 200, got {status} with {peering}"
    );
    peering["TransitGatewayPeering"]["TransitGatewayPeeringAttachmentId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: no TransitGatewayPeeringAttachmentId in {peering}")
        })
        .to_string()
}

/// The `VersionId` `GetContextVersion` reports for `store`.
async fn version_of(emulator: &Emulator, case: &str, store: &str) -> String {
    let (status, body) = get_version(emulator, store).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetContextVersion expected 200, got {status} with {body}"
    );
    body["VersionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no VersionId in {body}"))
        .to_string()
}

/// The context entries `ListContexts` reports for `store`, as (ContextId, PublicId) pairs,
/// beside the version the listing reports.
async fn contexts_of(emulator: &Emulator, case: &str, store: &str) -> (Vec<(String, String)>, String) {
    let (status, body) = list_contexts(emulator, store).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListContexts expected 200, got {status} with {body}"
    );
    let entries = body["Contexts"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no Contexts in {body}"))
        .iter()
        .map(|entry| {
            assert_eq!(
                (
                    entry["ContextType"].as_str(),
                    entry["AttachmentType"].as_str(),
                    entry["Region"].as_str(),
                    entry["SegmentType"].as_str(),
                    entry["AvailabilityZone"].as_str(),
                ),
                (
                    Some(CONTEXT_TYPE_ATTACHMENT),
                    Some(CONTEXT_ATTACHMENT_TYPE_PEERING),
                    Some(EDGE),
                    None,
                    None,
                ),
                "case {case:?}: every entry describes the attachment a peering left on an \
                 observed gateway, got {entry}"
            );
            (
                entry["ContextId"].as_str().unwrap_or_default().to_string(),
                entry["PublicId"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    let version = body["VersionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no VersionId in {body}"))
        .to_string();
    (entries, version)
}

#[tokio::test]
async fn an_associated_gateway_brings_its_peering_attachment_into_the_stores_contexts() {
    let emulator = Emulator::new();
    let fixture = fixture(&emulator, "contexts").await;

    // Two transit gateways peered with the core network, so a store that observes one of them
    // holds that one's attachment and not the other's.
    let observed = gateway_arn(1);
    let unobserved = gateway_arn(2);
    let observed_attachment = peer(&emulator, "observed", &fixture, &observed).await;
    let unobserved_attachment = peer(&emulator, "unobserved", &fixture, &unobserved).await;
    assert_ne!(
        observed_attachment, unobserved_attachment,
        "each peering leaves its own attachment on the gateway it peers with"
    );

    // Before anything is associated the store observes no gateway, so it holds no context
    // entry and the version it reports is the one that empty set is.
    let (entries, listed_version) = contexts_of(&emulator, "before the associate", &fixture.store).await;
    assert_eq!(
        entries,
        Vec::new(),
        "a store that observes no gateway holds no context entry"
    );
    let empty_version = version_of(&emulator, "before the associate", &fixture.store).await;
    assert_eq!(
        listed_version, empty_version,
        "the listing and the version reader must answer the same version for the same entries"
    );

    let (status, association) = associate(
        &emulator,
        &fixture.store,
        json!({ "TransitGatewayArn": observed }),
    )
    .await;
    assert_eq!(
        status, 200,
        "AssociateContextStore expected 200, got {status} with {association}"
    );
    let reported = association["ContextStoreAssociation"].clone();
    assert_eq!(
        (
            reported["ContextStoreId"].as_str(),
            reported["TransitGatewayArn"].as_str(),
            reported["State"].as_str(),
        ),
        (
            Some(fixture.store.as_str()),
            Some(observed.as_str()),
            // "The association is in the ASSOCIATING state when it's created, and changes to
            // ASSOCIATED when it's complete."
            Some(ASSOCIATION_STATE_ASSOCIATING),
        ),
        "the associate must report the association it stored, got {association}"
    );
    assert!(
        reported["CreatedAt"].as_f64().is_some(),
        "the associate must report when the association was made, got {association}"
    );

    // The transition is owed by the clock: the suite looks again until the association is
    // ASSOCIATED rather than timing it.
    poll_until("the association settles", || async {
        let (status, body) = get_association(&emulator, &fixture.store, &observed).await;
        status == 200
            && body["ContextStoreAssociation"]["State"].as_str() == Some(ASSOCIATION_STATE_ASSOCIATED)
    })
    .await;

    // The listing reports exactly the gateway the store observes.
    let (status, listed) = list_associations(&emulator, &fixture.store).await;
    assert_eq!(
        status, 200,
        "ListContextStoreAssociations expected 200, got {status} with {listed}"
    );
    let arns: Vec<&str> = listed["ContextStoreAssociations"]
        .as_array()
        .unwrap_or_else(|| panic!("no ContextStoreAssociations in {listed}"))
        .iter()
        .map(|entry| entry["TransitGatewayArn"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        arns,
        vec![observed.as_str()],
        "the listing must report the one gateway the store observes, got {listed}"
    );

    // The context entries are computed from what the observed gateway is connected to: the
    // attachment the peering left on it, and nothing of the gateway nobody associated.
    let (entries, version) = contexts_of(&emulator, "after the associate", &fixture.store).await;
    assert_eq!(
        entries,
        vec![(
            format!("{}/{observed_attachment}", fixture.store),
            observed_attachment.clone()
        )],
        "the store must hold the attachment of the gateway it observes and no other"
    );
    assert_ne!(
        version, empty_version,
        "an entry set that has changed must answer a different version"
    );
    assert_eq!(
        version,
        version_of(&emulator, "after the associate", &fixture.store).await,
        "two reads of an unchanged entry set must answer the same version"
    );

    // "To get the context entries that were added or removed after this version, specify the
    // returned VersionId in a ListContextChanges request."
    let (status, changes) = list_changes(&emulator, &fixture.store, &empty_version).await;
    assert_eq!(
        status, 200,
        "ListContextChanges expected 200, got {status} with {changes}"
    );
    assert_eq!(
        (
            changes["FromVersionId"].as_str(),
            changes["ToVersionId"].as_str()
        ),
        (Some(empty_version.as_str()), Some(version.as_str())),
        "the changes must run from the version asked for to the one the entries are now, got {changes}"
    );
    let changed: Vec<(&str, &str)> = changes["ContextChanges"]
        .as_array()
        .unwrap_or_else(|| panic!("no ContextChanges in {changes}"))
        .iter()
        .map(|change| {
            (
                change["ChangeType"].as_str().unwrap_or_default(),
                change["Context"]["PublicId"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        changed,
        vec![(CONTEXT_CHANGE_ADDED, observed_attachment.as_str())],
        "the entry the associate brought in must be reported as added, got {changes}"
    );

    // Asking what changed since the CURRENT version is answered with no change at all.
    let (status, none) = list_changes(&emulator, &fixture.store, &version).await;
    assert_eq!(
        status, 200,
        "ListContextChanges from the current version expected 200, got {status} with {none}"
    );
    assert_eq!(
        none["ContextChanges"].as_array().map(Vec::len),
        Some(0),
        "nothing has changed since the current version, got {none}"
    );

    // A version this store never issued names no entry set to compare against.
    let (status, refused) = list_changes(&emulator, &fixture.store, "0123456789abcdef").await;
    assert_eq!(
        status, 400,
        "an unissued version: expected 400, got {status} with {refused}"
    );
    assert_eq!(
        (
            error_code(&refused),
            refused["Fields"][0]["Name"].as_str()
        ),
        ("ValidationException", Some(FIELD_FROM_VERSION_ID)),
        "the refusal must name the version member, got {refused}"
    );

    // The disassociate removes the tie, reports it as DISASSOCIATING, and takes the entry it
    // brought in with it: a later change listing reports that entry as removed.
    let (status, removed) = disassociate(&emulator, &fixture.store, &observed).await;
    assert_eq!(
        status, 200,
        "DisassociateContextStore expected 200, got {status} with {removed}"
    );
    assert_eq!(
        removed["ContextStoreAssociation"]["State"].as_str(),
        Some(ASSOCIATION_STATE_DISASSOCIATING),
        "the disassociate must report the association it removed, got {removed}"
    );
    let (status, gone) = get_association(&emulator, &fixture.store, &observed).await;
    assert_eq!(
        status, 404,
        "GetContextStoreAssociation after the disassociate expected 404, got {status} with {gone}"
    );
    assert_eq!(
        (
            error_code(&gone),
            gone["ResourceType"].as_str(),
            gone["ResourceId"].as_str()
        ),
        (
            "ResourceNotFoundException",
            Some(CONTEXT_STORE_ASSOCIATION_KIND),
            Some(format!("{}/{observed}", fixture.store).as_str())
        ),
        "the refusal must name the pair as the missing resource, got {gone}"
    );
    let (entries, after) = contexts_of(&emulator, "after the disassociate", &fixture.store).await;
    assert_eq!(
        entries,
        Vec::new(),
        "a store that observes no gateway again holds no context entry"
    );
    assert_eq!(
        after, empty_version,
        "the entry set is the one it was before the associate, so its version is too"
    );
    let (status, changes) = list_changes(&emulator, &fixture.store, &version).await;
    assert_eq!(
        status, 200,
        "ListContextChanges after the disassociate expected 200, got {status} with {changes}"
    );
    assert_eq!(
        changes["ContextChanges"]
            .as_array()
            .unwrap_or_else(|| panic!("no ContextChanges in {changes}"))
            .iter()
            .map(|change| (
                change["ChangeType"].as_str().unwrap_or_default(),
                change["Context"]["PublicId"].as_str().unwrap_or_default()
            ))
            .collect::<Vec<(&str, &str)>>(),
        vec![(CONTEXT_CHANGE_REMOVED, observed_attachment.as_str())],
        "the entry the disassociate took out must be reported as removed, got {changes}"
    );
}

#[tokio::test]
async fn every_page_of_one_context_listing_is_served_from_the_version_its_first_page_reported() {
    let emulator = Emulator::new();
    let fixture = fixture(&emulator, "paged contexts").await;

    // Two gateways peered and observed, so the entry set has two entries to page over.
    let first_gateway = gateway_arn(11);
    let second_gateway = gateway_arn(12);
    let first_attachment = peer(&emulator, "first", &fixture, &first_gateway).await;
    let second_attachment = peer(&emulator, "second", &fixture, &second_gateway).await;
    for gateway in [&first_gateway, &second_gateway] {
        let (status, body) = associate(
            &emulator,
            &fixture.store,
            json!({ "TransitGatewayArn": gateway }),
        )
        .await;
        assert_eq!(
            status, 200,
            "associating {gateway}: expected 200, got {status} with {body}"
        );
    }
    let (entries, version) = contexts_of(&emulator, "both gateways", &fixture.store).await;
    let mut observed: Vec<String> = vec![first_attachment.clone(), second_attachment.clone()];
    observed.sort();
    assert_eq!(
        entries
            .iter()
            .map(|(_, public_id)| public_id.clone())
            .collect::<Vec<String>>(),
        observed,
        "the store must hold the attachment of each gateway it observes"
    );

    // One entry per page, and the walk is taken while the entry set CHANGES underneath it:
    // "all pages of the same request return the same version" (`smithy_query query="doc"
    // shape="ListContextsResponse" member="VersionId"`), so every page of this walk reports
    // the version the first page did and the entries that version held.
    let (status, first_page) = emulator
        .get(&format!(
            "/context-stores/{}/contexts?maxResults=1",
            fixture.store
        ))
        .await;
    assert_eq!(
        status, 200,
        "the first page: expected 200, got {status} with {first_page}"
    );
    assert_eq!(
        (
            first_page["VersionId"].as_str(),
            first_page["Contexts"].as_array().map(Vec::len)
        ),
        (Some(version.as_str()), Some(1)),
        "the first page must report one entry and the version the whole set is, got {first_page}"
    );
    let token = first_page["NextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("the first of two pages must carry a token, got {first_page}"))
        .to_string();

    // The second gateway is disassociated between the pages, which changes what the store
    // observes — and so what a NEW listing would report. The disassociate waits for the
    // association to be `ASSOCIATED`, which is the transition the clock owes it.
    poll_until("the second association settles", || async {
        get_association(&emulator, &fixture.store, &second_gateway)
            .await
            .1["ContextStoreAssociation"]["State"]
            .as_str()
            == Some(ASSOCIATION_STATE_ASSOCIATED)
    })
    .await;
    let (status, body) = disassociate(&emulator, &fixture.store, &second_gateway).await;
    assert_eq!(
        status, 200,
        "the disassociate between pages: expected 200, got {status} with {body}"
    );
    let (now_held, now_version) = contexts_of(&emulator, "after the disassociate", &fixture.store).await;
    assert_eq!(
        now_held
            .iter()
            .map(|(_, public_id)| public_id.clone())
            .collect::<Vec<String>>(),
        vec![first_attachment.clone()],
        "a new listing reports what the store observes now"
    );
    assert_ne!(
        now_version, version,
        "an entry set that has changed answers a different version"
    );

    // The continuation is still served from the version the walk started at: the entry the
    // first page did not report, and that same version id.
    let (status, second_page) = emulator
        .get(&format!(
            "/context-stores/{}/contexts?maxResults=1&nextToken={}",
            fixture.store,
            escape(&token)
        ))
        .await;
    assert_eq!(
        status, 200,
        "the second page: expected 200, got {status} with {second_page}"
    );
    let walked: Vec<String> = first_page["Contexts"]
        .as_array()
        .into_iter()
        .chain(second_page["Contexts"].as_array())
        .flatten()
        .map(|entry| entry["PublicId"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        (second_page["VersionId"].as_str(), walked),
        (Some(version.as_str()), observed),
        "every page of one walk must report one version and, together, the entries it held, got {second_page}"
    );
    assert!(
        second_page["NextToken"].is_null(),
        "the last page of the walk carries no token, got {second_page}"
    );
}

#[tokio::test]
async fn an_associate_is_refused_unless_the_gateway_is_registered_and_observed_by_no_other_store() {
    let emulator = Emulator::new();
    let fixture = fixture(&emulator, "associate-refusals").await;

    // Each row is a string that names no transit gateway, so every one is a field failure on
    // the member that carried it — spanning what the rule generalises over: no ARN at all,
    // another service, another EC2 resource type, and an ARN naming no Region.
    let own = crate::transit_gateway_peering::own_account();
    for (case, arn) in [
        ("a bare gateway id", "tgw-00000001".to_string()),
        (
            "an ARN of this service",
            expected_arn("transit-gateway", "tgw-00000001"),
        ),
        (
            "another EC2 resource type",
            format!("arn:aws:ec2:{EDGE}:{own}:vpc/vpc-00000001"),
        ),
        (
            "no Region in the ARN",
            format!("arn:aws:ec2::{own}:transit-gateway/tgw-00000001"),
        ),
        ("an empty ARN", String::new()),
    ] {
        let (status, refused) = associate(
            &emulator,
            &fixture.store,
            json!({ "TransitGatewayArn": arn }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: AssociateContextStore on {arn:?}: expected 400, got {status} with {refused}"
        );
        assert_eq!(
            (
                error_code(&refused),
                refused["Fields"][0]["Name"].as_str()
            ),
            ("ValidationException", Some(FIELD_TRANSIT_GATEWAY_ARN)),
            "case {case:?}: the refusal must name the gateway member, got {refused}"
        );
    }

    // A request carrying no gateway at all asks for an association with nothing.
    let (status, refused) = associate(&emulator, &fixture.store, json!({})).await;
    assert_eq!(
        status, 400,
        "no gateway member: expected 400, got {status} with {refused}"
    );

    // "The transit gateway must be registered with the global network of the context store":
    // a well-formed ARN nothing registered there names no gateway this global network knows.
    let unregistered = gateway_arn(7);
    let (status, refused) = associate(
        &emulator,
        &fixture.store,
        json!({ "TransitGatewayArn": unregistered }),
    )
    .await;
    assert_eq!(
        status, 400,
        "an unregistered gateway: expected 400, got {status} with {refused}"
    );
    assert_eq!(
        (
            error_code(&refused),
            refused["Fields"][0]["Name"].as_str()
        ),
        ("ValidationException", Some(FIELD_TRANSIT_GATEWAY_ARN)),
        "the refusal must name the gateway member, got {refused}"
    );
    let (status, gone) = get_association(&emulator, &fixture.store, &unregistered).await;
    assert_eq!(
        status, 404,
        "a refused associate must have stored nothing, got {status} with {gone}"
    );

    // A registered gateway is associated once; the same request repeated has nothing left to
    // create and answers the stored association.
    let shared = gateway_arn(8);
    peer(&emulator, "shared", &fixture, &shared).await;
    let (status, first) = associate(
        &emulator,
        &fixture.store,
        json!({ "TransitGatewayArn": shared }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the first associate: expected 200, got {status} with {first}"
    );
    let (status, repeated) = associate(
        &emulator,
        &fixture.store,
        json!({ "TransitGatewayArn": shared }),
    )
    .await;
    assert_eq!(
        status, 200,
        "a repeated associate: expected 200, got {status} with {repeated}"
    );
    assert_eq!(
        repeated["ContextStoreAssociation"]["CreatedAt"],
        first["ContextStoreAssociation"]["CreatedAt"],
        "a repeated associate must answer the association the first call stored, got {repeated}"
    );

    // "A transit gateway … can't be associated with more than one context store": a second
    // store in the same global network is refused the gateway the first one observes.
    let (status, created) = create(&emulator, &fixture.network, json!({})).await;
    assert_eq!(
        status, 200,
        "the second store: expected 200, got {status} with {created}"
    );
    let second = id_of("the second store", &created);
    await_available(&emulator, "the second store", &second).await;
    let (status, conflict) = associate(
        &emulator,
        &second,
        json!({ "TransitGatewayArn": shared }),
    )
    .await;
    assert_eq!(
        status, 409,
        "a gateway another store observes: expected 409, got {status} with {conflict}"
    );
    assert_eq!(
        (
            error_code(&conflict),
            conflict["ResourceType"].as_str(),
            conflict["ResourceId"].as_str()
        ),
        (
            "ConflictException",
            Some(CONTEXT_STORE_ASSOCIATION_KIND),
            Some(format!("{}/{shared}", fixture.store).as_str())
        ),
        "the conflict must name the association that already holds the gateway, got {conflict}"
    );

    // "You must disassociate all transit gateways from the context store before you can
    // delete it."
    let (status, refused) = delete(&emulator, &fixture.store).await;
    assert_eq!(
        status, 400,
        "a delete with an association held: expected 400, got {status} with {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "ValidationException",
        "the dependency refusal is a validation failure, got {refused}"
    );
    assert_eq!(
        store_of("still stored", &get(&emulator, &fixture.store).await.1)["ContextStoreId"]
            .as_str(),
        Some(fixture.store.as_str()),
        "a refused delete must leave the store stored"
    );

    // Once the gateway is disassociated the store deletes, and its id names nothing.
    poll_until("the association settles", || async {
        get_association(&emulator, &fixture.store, &shared)
            .await
            .1["ContextStoreAssociation"]["State"]
            .as_str()
            == Some(ASSOCIATION_STATE_ASSOCIATED)
    })
    .await;
    let (status, body) = disassociate(&emulator, &fixture.store, &shared).await;
    assert_eq!(
        status, 200,
        "the disassociate: expected 200, got {status} with {body}"
    );
    let (status, body) = delete(&emulator, &fixture.store).await;
    assert_eq!(
        status, 200,
        "the delete once nothing is associated: expected 200, got {status} with {body}"
    );
}

#[tokio::test]
async fn every_operation_that_addresses_a_context_store_answers_an_unknown_id_as_not_found() {
    let emulator = Emulator::new();
    let network = emulator.create_global_network("not-found").await;

    // One store that does exist, so the refusals below can be shown to have left the store
    // exactly as they found it.
    let (status, created) = create(&emulator, &network, json!({ "Description": "kept" })).await;
    assert_eq!(
        status, 200,
        "the control store: expected 200, got {status} with {created}"
    );
    let kept = id_of("kept", &created);
    await_available(&emulator, "kept", &kept).await;

    // A store that was created and then deleted names nothing just as one that never existed
    // does, so its id is one more row of the same table; the widths span the published bounds
    // of the modelled `ContextStoreId` pattern (`^context-store-([0-9a-f]{8,17})$`).
    let (status, created) = create(&emulator, &network, json!({})).await;
    assert_eq!(
        status, 200,
        "the store to delete: expected 200, got {status} with {created}"
    );
    let deleted = id_of("deleted", &created);
    await_available(&emulator, "deleted", &deleted).await;
    let (status, body) = delete(&emulator, &deleted).await;
    assert_eq!(
        status, 200,
        "deleting the store: expected 200, got {status} with {body}"
    );

    let gateway = gateway_arn(3);
    for unknown in [
        "context-store-0123abcd".to_string(),
        "context-store-00000000ffff".to_string(),
        "context-store-0123456789abcdef1".to_string(),
        deleted.clone(),
    ] {
        for (operation, (status, body)) in [
            ("GetContextStore", get(&emulator, &unknown).await),
            (
                "UpdateContextStore",
                update(&emulator, &unknown, json!({ "Description": "x" })).await,
            ),
            ("DeleteContextStore", delete(&emulator, &unknown).await),
            (
                "AssociateContextStore",
                associate(&emulator, &unknown, json!({ "TransitGatewayArn": gateway })).await,
            ),
            (
                "DisassociateContextStore",
                disassociate(&emulator, &unknown, &gateway).await,
            ),
            (
                "GetContextStoreAssociation",
                get_association(&emulator, &unknown, &gateway).await,
            ),
            (
                "ListContextStoreAssociations",
                list_associations(&emulator, &unknown).await,
            ),
            ("ListContexts", list_contexts(&emulator, &unknown).await),
            ("GetContextVersion", get_version(&emulator, &unknown).await),
            (
                "ListContextChanges",
                list_changes(&emulator, &unknown, "any").await,
            ),
        ] {
            assert_eq!(
                status, 404,
                "case {unknown:?}: {operation} expected 404, got {status} with {body}"
            );
            assert_eq!(
                (
                    error_code(&body),
                    body["ResourceType"].as_str(),
                    body["ResourceId"].as_str()
                ),
                (
                    "ResourceNotFoundException",
                    Some(CONTEXT_STORE_KIND),
                    Some(unknown.as_str())
                ),
                "case {unknown:?}: {operation} must name the store as the missing resource, got {body}"
            );
        }
    }

    // A create under a global network that names nothing is the field failure on the member
    // that carried the reference, like every create of this service.
    let (status, refused) = create(
        &emulator,
        "global-network-0123456789abcdef1",
        json!({ "Description": "orphan" }),
    )
    .await;
    assert_eq!(
        status, 400,
        "a create under an unknown global network: expected 400, got {status} with {refused}"
    );
    assert_eq!(
        (
            error_code(&refused),
            refused["Fields"][0]["Name"].as_str()
        ),
        ("ValidationException", Some(FIELD_GLOBAL_NETWORK_ID)),
        "the refusal must name the global network member, got {refused}"
    );

    // The store that does exist is still exactly the one its create stored.
    assert_eq!(
        store_of("kept", &get(&emulator, &kept).await.1)["Description"].as_str(),
        Some("kept"),
        "the refusals must leave the stored store untouched"
    );
}

/// One row of the not-available table: an operation whose documentation requires the context
/// store to be `AVAILABLE`, and the status it answers for one that is not.
///
/// The two that model a `ConflictException` answer 409; the three readers of a store's
/// contexts model none (`smithy_query query="operation"
/// operation="ListContexts,GetContextVersion,ListContextChanges"`), so they answer the
/// validation failure of the request against the stored store.
struct NotAvailableCase {
    operation: &'static str,
    status: u16,
}

/// The operations that require an `AVAILABLE` store, with the status each answers.
fn not_available_cases() -> Vec<NotAvailableCase> {
    vec![
        NotAvailableCase {
            operation: "UpdateContextStore",
            status: 409,
        },
        NotAvailableCase {
            operation: "DeleteContextStore",
            status: 409,
        },
        NotAvailableCase {
            operation: "AssociateContextStore",
            status: 409,
        },
        NotAvailableCase {
            operation: "ListContexts",
            status: 400,
        },
        NotAvailableCase {
            operation: "GetContextVersion",
            status: 400,
        },
        NotAvailableCase {
            operation: "ListContextChanges",
            status: 400,
        },
    ]
}

/// Call `operation` against the store `id`; `from` is the version a change listing starts
/// from, which the other rows do not use.
async fn call_operation(
    emulator: &Emulator,
    operation: &str,
    id: &str,
    gateway: &str,
    from: &str,
) -> (u16, Value) {
    match operation {
        "UpdateContextStore" => update(emulator, id, json!({ "Description": "x" })).await,
        "DeleteContextStore" => delete(emulator, id).await,
        "AssociateContextStore" => {
            associate(emulator, id, json!({ "TransitGatewayArn": gateway })).await
        }
        "ListContexts" => list_contexts(emulator, id).await,
        "GetContextVersion" => get_version(emulator, id).await,
        "ListContextChanges" => list_changes(emulator, id, from).await,
        other => panic!("the table names no operation {other:?}"),
    }
}

#[tokio::test]
async fn a_store_that_is_not_available_takes_no_change_and_reports_no_contexts() {
    let emulator = Emulator::new();
    let network = emulator.create_global_network("pending").await;
    let gateway = gateway_arn(4);

    // Each row gets a store of its OWN, called the instant its create answered: a store
    // answered by its create is `PENDING`, because the span the clock owes it has not
    // elapsed, and every operation that documents "the context store must be in the AVAILABLE
    // state" refuses one. Nothing here sleeps or asserts on how long anything took.
    for case in not_available_cases() {
        let NotAvailableCase { operation, status } = case;
        let (created_status, created) = create(&emulator, &network, json!({})).await;
        assert_eq!(
            created_status, 200,
            "case {operation:?}: the pending store: expected 200, got {created_status} with {created}"
        );
        let store = id_of(operation, &created);
        assert_eq!(
            store_of(operation, &created)["State"].as_str(),
            Some(STATE_PENDING),
            "case {operation:?}: a store answered by its create is PENDING, got {created}"
        );

        let (answered, body) = call_operation(&emulator, operation, &store, &gateway, "any").await;
        assert_eq!(
            answered, status,
            "case {operation:?}: on a PENDING store: expected {status}, got {answered} with {body}"
        );
        let code = if status == 409 {
            "ConflictException"
        } else {
            "ValidationException"
        };
        assert_eq!(
            error_code(&body),
            code,
            "case {operation:?}: on a PENDING store must answer {code}, got {body}"
        );
        if status == 409 {
            assert_eq!(
                (body["ResourceType"].as_str(), body["ResourceId"].as_str()),
                (Some(CONTEXT_STORE_KIND), Some(store.as_str())),
                "case {operation:?}: must name the store the conflict is about, got {body}"
            );
        } else {
            assert_eq!(
                body["Fields"][0]["Name"].as_str(),
                Some(FIELD_CONTEXT_STORE_ID),
                "case {operation:?}: must name the member that addressed the store, got {body}"
            );
        }

        // Once the transition the clock owes falls due the same call is served rather than
        // refused, so the refusal above is about the state and nothing else. A change listing
        // is served the version the store has issued, since a version it never issued is
        // refused whatever state the store is in.
        await_available(&emulator, operation, &store).await;
        let from = if operation == "ListContextChanges" {
            version_of(&emulator, operation, &store).await
        } else {
            "any".to_string()
        };
        let (served, body) = call_operation(&emulator, operation, &store, &gateway, &from).await;
        assert_ne!(
            served, status,
            "case {operation:?}: once the store is AVAILABLE the call must no longer be refused for its state, got {served} with {body}"
        );
    }
}

#[tokio::test]
async fn one_client_token_holds_a_single_context_store_and_the_quota_bounds_the_rest() {
    let emulator = Emulator::new();
    let network = emulator.create_global_network("idempotency").await;

    // Each row: what the retry changes about the request the token first carried, and the
    // status it must answer — nothing changed is the stored store, anything else a conflict.
    let token = "token-for-one-context-store";
    let body = json!({
        "Description": "tokened",
        "Tags": [tag("Name", "tokened")],
        "ClientToken": token,
    });
    let (status, created) = create(&emulator, &network, body.clone()).await;
    assert_eq!(
        status, 200,
        "the first create under a client token: expected 200, got {status} with {created}"
    );
    let id = id_of("tokened", &created);

    for (case, retried, expected) in [
        ("the same request", body.clone(), 200),
        (
            "another description",
            json!({
                "Description": "other",
                "Tags": [tag("Name", "tokened")],
                "ClientToken": token,
            }),
            409,
        ),
        (
            "other tags",
            json!({
                "Description": "tokened",
                "Tags": [tag("Name", "other")],
                "ClientToken": token,
            }),
            409,
        ),
        (
            "no tags at all",
            json!({ "Description": "tokened", "ClientToken": token }),
            409,
        ),
    ] {
        let (status, answer) = create(&emulator, &network, retried).await;
        assert_eq!(
            status, expected,
            "case {case:?}: the token retried: expected {expected}, got {status} with {answer}"
        );
        if expected == 200 {
            assert_eq!(
                id_of(case, &answer),
                id,
                "case {case:?}: the token must answer the store it first stored, got {answer}"
            );
        } else {
            assert_eq!(
                (
                    error_code(&answer),
                    answer["ResourceId"].as_str(),
                    answer["ResourceType"].as_str()
                ),
                (
                    "ConflictException",
                    Some(id.as_str()),
                    Some(CONTEXT_STORE_KIND)
                ),
                "case {case:?}: the conflict must name the store the token stored, got {answer}"
            );
        }
    }

    // Exactly one store was stored under the token: the listing of this global network holds
    // it once.
    let (status, listed) = list_stores(&emulator, &format!("globalNetworkId={network}")).await;
    assert_eq!(
        status, 200,
        "the listing: expected 200, got {status} with {listed}"
    );
    assert_eq!(
        listed["ContextStores"].as_array().map(Vec::len),
        Some(1),
        "a reused token must not have stored a second store, got {listed}"
    );

    // The quota bounds how many stores one global network can be made to hold; the cap comes
    // from the service's own constant, so this test cannot drift from it.
    for index in 1..MAX_CONTEXT_STORES_PER_GLOBAL_NETWORK {
        let (status, body) = create(
            &emulator,
            &network,
            json!({ "Description": index.to_string() }),
        )
        .await;
        assert_eq!(
            status, 200,
            "store {index} of the cap: expected 200, got {status} with {body}"
        );
    }
    let (status, refused) = create(&emulator, &network, json!({ "Description": "one too many" }))
        .await;
    assert_eq!(
        status, 402,
        "one store past the cap: expected 402, got {status} with {refused}"
    );
    assert_eq!(
        (
            error_code(&refused),
            refused["ResourceId"].as_str()
        ),
        ("ServiceQuotaExceededException", Some(network.as_str())),
        "the quota refusal must name its global network, got {refused}"
    );
}
