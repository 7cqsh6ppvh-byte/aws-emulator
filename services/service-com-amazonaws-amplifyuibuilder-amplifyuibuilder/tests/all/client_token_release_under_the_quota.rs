// SPDX-License-Identifier: CC0-1.0

//! The ONE bound each stored kind of this service keeps BOTH of its maps under: the
//! records it holds and the `clientToken` entries that name them.
//!
//! The RULE: every remove of a kind releases that record's client tokens with it, so a
//! kind's token map never holds an entry for a record the store no longer has and its size
//! is bounded by the same quota that bounds the kind's records — `COMPONENT_QUOTA`,
//! `FORM_QUOTA` and `THEME_QUOTA`, one per kind a delete removes. A kind this service
//! models no delete for releases nothing, so its quota bounds its token map through the one
//! entry each create remembers instead.
//!
//! The rows span every kind that keeps such a map — the component, the form and the theme,
//! which `DeleteComponent`, `DeleteForm` and `DeleteTheme` remove, and the codegen job,
//! which nothing removes — and the two tests check the rule from both ends:
//!
//! * on an arbitrary create/delete churn, the map holds exactly one entry per surviving
//!   record of its kind and each surviving token still replays its own record;
//! * at the kind's own quota, where the bound is observable: the map is at the quota too,
//!   a create under a fresh token is refused, a delete frees one entry of BOTH maps, and
//!   the create that takes the freed slot puts both back at the bound.
//!
//! Each case drives the store through the router — routing, deserialization, the handler,
//! the persisted state and serialization, the same path a client takes — and reads the
//! resulting maps off the shared engine's state, the way `codegen_job_published_members.rs`
//! does. Each suite in this crate carries its own request harness (see
//! `client_token_bookkeeping.rs`), so this one does too.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_amplifyuibuilder_amplifyuibuilder::state::{
    service_state, CODEGEN_JOB_QUOTA, COMPONENT_QUOTA, FORM_QUOTA, THEME_QUOTA,
};
use service_com_amazonaws_amplifyuibuilder_amplifyuibuilder::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service: it is what routes a request to the
/// amplifyuibuilder service.
const SIGNED_FOR_AMPLIFYUIBUILDER: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/amplifyuibuilder/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The app environment every case addresses. The app id is spelled for `AppId`'s
/// `^d[a-z0-9]+$` pattern, which `StartCodegenJob` constrains its `appId` by.
const APP_ID: &str = "d1234abcd";
const ENVIRONMENT: &str = "staging";

/// A stored kind of this service whose create carries a `clientToken` and whose store this
/// emulator holds under a quota of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Component,
    Form,
    Theme,
    CodegenJob,
}

impl Kind {
    /// Every kind that keeps a client-token map: the three a delete removes and the codegen
    /// job, whose start carries the same `@idempotencyToken`.
    const ALL: [Self; 4] = [Self::Component, Self::Form, Self::Theme, Self::CodegenJob];

    /// The collection segment of the kind's URIs, as the model's `@http` uri spells it.
    fn collection(self) -> &'static str {
        match self {
            Self::Component => "components",
            Self::Form => "forms",
            Self::Theme => "themes",
            Self::CodegenJob => "codegen-jobs",
        }
    }

    /// The bound this emulator holds the kind's store under, read off the state module
    /// rather than spelled here.
    fn quota(self) -> usize {
        match self {
            Self::Component => COMPONENT_QUOTA,
            Self::Form => FORM_QUOTA,
            Self::Theme => THEME_QUOTA,
            Self::CodegenJob => CODEGEN_JOB_QUOTA,
        }
    }

    /// The status the kind's create answers past its bound: the three creates declare
    /// `ServiceQuotaExceededException` (402) and `StartCodegenJob` declares
    /// `ThrottlingException` (429) — `emulator_store_bound_refusals.rs` pins each against
    /// the shipped model.
    fn refusal(self) -> u16 {
        match self {
            Self::CodegenJob => 429,
            _ => 402,
        }
    }

    /// Whether this service models a DELETE of the kind, and so whether its token map is
    /// ever released.
    fn deletable(self) -> bool {
        !matches!(self, Self::CodegenJob)
    }

    /// A create payload the kind's create accepts: every member its `...ToCreate` shape
    /// requires, and nothing a case is not about. A codegen job carries no name.
    fn payload(self, name: &str) -> Value {
        match self {
            Self::Component => json!({
                "name": name,
                "componentType": "View",
                "properties": {},
                "variants": [],
                "overrides": {},
                "bindingProperties": {},
            }),
            Self::Form => json!({
                "name": name,
                "formActionType": "create",
                "dataType": {"dataSourceType": "DataStore", "dataTypeName": "Post"},
                "fields": {},
                "style": {},
                "sectionalElements": {},
                "schemaVersion": "1.0",
            }),
            Self::Theme => json!({"name": name, "values": []}),
            Self::CodegenJob => json!({"renderConfig": {"react": {}}}),
        }
    }
}

/// One emulator whose state the case can read: a router carrying only this service, over
/// an engine the test keeps a handle on.
struct Probed {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Probed {
    /// How many `clientToken` entries the kind's map holds right now.
    fn remembered(&self, kind: Kind) -> usize {
        let state =
            service_state(&*self.engine).expect("the in-memory engine carries this service's store");
        let store = state.lock();
        match kind {
            Kind::Component => store.component_tokens.remembered(),
            Kind::Form => store.form_tokens.remembered(),
            Kind::Theme => store.theme_tokens.remembered(),
            Kind::CodegenJob => store.codegen_job_tokens.remembered(),
        }
    }
}

fn probed_emulator() -> Probed {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    Probed { router, engine }
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The record id the answer carries, or the empty string. Every create and every read
    /// of these kinds binds its record to `@httpPayload`, so the body IS the record.
    fn id(&self) -> String {
        self.body["id"].as_str().unwrap_or_default().to_string()
    }

    /// The sentence a refusal carries, or the empty string.
    fn message(&self) -> String {
        self.body["message"].as_str().unwrap_or_default().to_string()
    }
}

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "amplifyuibuilder.eu-west-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_AMPLIFYUIBUILDER);
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

fn collection_uri(kind: Kind) -> String {
    format!(
        "/app/{APP_ID}/environment/{ENVIRONMENT}/{}",
        kind.collection()
    )
}

/// Create (or start) one record of `kind` under `token`.
async fn create(probed: &Probed, kind: Kind, name: &str, token: &str) -> Answer {
    let uri = format!("{}?clientToken={token}", collection_uri(kind));
    call(&probed.router, "POST", &uri, Some(kind.payload(name))).await
}

async fn create_ok(probed: &Probed, case: &str, kind: Kind, name: &str, token: &str) -> String {
    let answer = create(probed, kind, name, token).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: a create of {kind:?} under token {token:?} must answer HTTP 200, \
         got {} with {:?}",
        answer.status, answer.body
    );
    let id = answer.id();
    assert!(
        !id.is_empty(),
        "case {case:?}: a create of {kind:?} must report the id it minted, got {:?}",
        answer.body
    );
    id
}

async fn read(probed: &Probed, kind: Kind, id: &str) -> Answer {
    call(
        &probed.router,
        "GET",
        &format!("{}/{id}", collection_uri(kind)),
        None,
    )
    .await
}

async fn delete_ok(probed: &Probed, case: &str, kind: Kind, id: &str) {
    let answer = call(
        &probed.router,
        "DELETE",
        &format!("{}/{id}", collection_uri(kind)),
        None,
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the delete of {kind:?} {id:?} must answer HTTP 200, got {} with {:?}",
        answer.status, answer.body
    );
}

/// The token the record at `index` was created under.
fn token_of(index: usize) -> String {
    format!("token-{index}")
}

/// Assert a create past the kind's bound is refused with the status that kind's create
/// declares, quoting the bound.
async fn assert_refused_at_the_bound(
    probed: &Probed,
    case: &str,
    kind: Kind,
    name: &str,
    token: &str,
) {
    let answer = create(probed, kind, name, token).await;
    assert_eq!(
        answer.status,
        kind.refusal(),
        "case {case:?}: a create of {kind:?} past its bound must answer HTTP {}, got {} \
         with {:?}",
        kind.refusal(),
        answer.status,
        answer.body
    );
    let message = answer.message();
    assert!(
        message.contains(&kind.quota().to_string()),
        "case {case:?}: the refusal must quote the bound {}, got {message:?}",
        kind.quota()
    );
}

/// The rule on an arbitrary churn, over every kind that keeps a token map: the map holds
/// one entry per record of its kind the store still has — no more — and each surviving
/// token still replays its own record.
///
/// The rows differ in how many records the churn creates and in which of them it deletes
/// (none, the first, the last, a run from the middle), so a map that kept a released
/// entry, or released one too many, shows up whatever the shape of the churn.
#[tokio::test]
async fn a_kinds_token_map_holds_one_entry_per_record_the_store_still_has() {
    let churns: [(&str, usize, &[usize]); 5] = [
        ("one record, nothing deleted", 1, &[]),
        ("four records, nothing deleted", 4, &[]),
        ("four records, the first deleted", 4, &[0]),
        ("five records, the last deleted", 5, &[4]),
        ("six records, a run from the middle deleted", 6, &[1, 2, 3]),
    ];

    for kind in Kind::ALL {
        for (churn, created, deleted) in churns {
            let case = format!("{kind:?}: {churn}");
            let probed = probed_emulator();

            let mut ids = Vec::new();
            for index in 0..created {
                ids.push(
                    create_ok(
                        &probed,
                        &case,
                        kind,
                        &format!("Record{index}"),
                        &token_of(index),
                    )
                    .await,
                );
            }
            assert_eq!(
                probed.remembered(kind),
                created,
                "case {case:?}: the map must remember one entry per create, got {}",
                probed.remembered(kind)
            );

            // Only a kind the service models a delete of can lose a record, so a row that
            // deletes one is driven on those kinds alone; the codegen job keeps every
            // entry it remembered, which is the other half of the rule.
            let removed: Vec<usize> = if kind.deletable() {
                deleted.to_vec()
            } else {
                Vec::new()
            };
            for index in &removed {
                delete_ok(&probed, &case, kind, &ids[*index]).await;
            }

            let surviving = created - removed.len();
            assert_eq!(
                probed.remembered(kind),
                surviving,
                "case {case:?}: a record's tokens are released with it, so the map must hold \
                 one entry per surviving record ({surviving}), got {}",
                probed.remembered(kind)
            );
            assert!(
                probed.remembered(kind) <= kind.quota(),
                "case {case:?}: the map must stay within the quota {}, got {}",
                kind.quota(),
                probed.remembered(kind)
            );

            // The entries that are left name the records that are left: each surviving
            // token still replays its own record, and no survivor was released by a
            // sibling's delete.
            for index in (0..created).filter(|index| !removed.contains(index)) {
                let case = format!("{case}, the token of record {index}");
                let replayed =
                    create_ok(&probed, &case, kind, &format!("Record{index}"), &token_of(index))
                        .await;
                assert_eq!(
                    replayed, ids[index],
                    "case {case:?}: the surviving record's token must still name it, got \
                     {replayed:?}"
                );
                assert_eq!(
                    probed.remembered(kind),
                    surviving,
                    "case {case:?}: a replay remembers no further entry, got {}",
                    probed.remembered(kind)
                );
            }

            // And a deleted record is gone from the store, so the entry released with it
            // named nothing that survived.
            for index in &removed {
                let answer = read(&probed, kind, &ids[*index]).await;
                assert_eq!(
                    answer.status, 404,
                    "case {case:?}: the deleted record {:?} must answer HTTP 404, got {} \
                     with {:?}",
                    ids[*index], answer.status, answer.body
                );
            }
        }
    }
}

/// The same rule where the bound is observable: with a kind's store at its own quota, its
/// token map is at that quota too, a create under a fresh token is refused, and a delete
/// frees exactly one entry of BOTH maps — which the create that takes the freed slot puts
/// back at the bound.
///
/// The rows are the kinds a delete removes, one per quota the release rule bounds.
#[tokio::test]
async fn at_its_quota_a_delete_frees_one_entry_of_both_a_kinds_maps() {
    for kind in Kind::ALL.into_iter().filter(|kind| kind.deletable()) {
        let case = format!("{kind:?}: at its quota");
        let probed = probed_emulator();

        let mut ids = Vec::with_capacity(kind.quota());
        for index in 0..kind.quota() {
            ids.push(
                create_ok(
                    &probed,
                    &case,
                    kind,
                    &format!("Held{index}"),
                    &token_of(index),
                )
                .await,
            );
        }
        assert_eq!(
            probed.remembered(kind),
            kind.quota(),
            "case {case:?}: a store at its quota remembers one token per record, got {}",
            probed.remembered(kind)
        );
        assert_refused_at_the_bound(&probed, &case, kind, "PastTheBound", "fresh-token").await;

        // A delete at the bound frees one record slot and the one token entry that named
        // it, so the map falls to one below the quota with the store.
        let released = ids[1].clone();
        delete_ok(&probed, &case, kind, &released).await;
        assert_eq!(
            probed.remembered(kind),
            kind.quota() - 1,
            "case {case:?}: the delete releases the one entry that named {released:?}, so the \
             map must hold {} entries, got {}",
            kind.quota() - 1,
            probed.remembered(kind)
        );

        // The freed slot is served, and taking it puts both maps back at the bound: the
        // quota bounds the token map exactly as it bounds the records.
        let minted = create_ok(&probed, &case, kind, "FreedSlot", "token-for-the-freed-slot").await;
        assert!(
            !ids.contains(&minted),
            "case {case:?}: the create into the freed slot must mint a new record, got the \
             held id {minted:?}"
        );
        assert_eq!(
            probed.remembered(kind),
            kind.quota(),
            "case {case:?}: the create into the freed slot remembers its own token, so the \
             map is at the quota again, got {}",
            probed.remembered(kind)
        );
        assert_refused_at_the_bound(
            &probed,
            &format!("{case}, the freed slot taken"),
            kind,
            "PastTheBoundAgain",
            "another-fresh-token",
        )
        .await;

        // The released token is free to name a record again — it mints a new one rather
        // than reporting the record that was removed.
        delete_ok(&probed, &case, kind, &ids[2]).await;
        let reminted = create_ok(&probed, &case, kind, "Reminted", &token_of(2)).await;
        assert_ne!(
            reminted, ids[2],
            "case {case:?}: the token of a deleted record names no record, so using it again \
             must mint a new one rather than report {:?}",
            ids[2]
        );
        let answer = read(&probed, kind, &reminted).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: the re-minted {reminted:?} must read back, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            probed.remembered(kind),
            kind.quota(),
            "case {case:?}: the re-minted record's token is the one entry remembered for it, \
             got {}",
            probed.remembered(kind)
        );
    }
}

/// The other side of the rule, on the kind nothing removes: this service models no delete
/// of a codegen job, so its token map is released by nothing and its quota bounds the map
/// through the one entry each start remembers — at the bound a start under a fresh token is
/// refused, and a start replaying a held token reports the job that token started and
/// remembers no further entry.
#[tokio::test]
async fn the_kind_no_delete_removes_is_bounded_through_its_starts() {
    let kind = Kind::CodegenJob;
    assert!(
        !kind.deletable(),
        "case {kind:?}: this test's premise is that the service models no delete of it"
    );

    let case = format!("{kind:?}: at its quota");
    let probed = probed_emulator();
    let mut ids = Vec::with_capacity(kind.quota());
    for index in 0..kind.quota() {
        ids.push(create_ok(&probed, &case, kind, &format!("Held{index}"), &token_of(index)).await);
    }
    assert_eq!(
        probed.remembered(kind),
        kind.quota(),
        "case {case:?}: one entry per job started, got {}",
        probed.remembered(kind)
    );
    assert_refused_at_the_bound(&probed, &case, kind, "PastTheBound", "fresh-token").await;

    // Rows differ in WHICH held token is replayed: the first entry remembered and the last
    // one. Neither start grows either map, so both are served at the bound.
    for index in [0, kind.quota() - 1] {
        let case = format!("{case}, replaying the token of job {index}");
        let replayed = create_ok(&probed, &case, kind, "Replayed", &token_of(index)).await;
        assert_eq!(
            replayed, ids[index],
            "case {case:?}: a start replaying a held token must report the job that token \
             started, got {replayed:?}"
        );
        assert_eq!(
            probed.remembered(kind),
            kind.quota(),
            "case {case:?}: a replay remembers no further entry, got {}",
            probed.remembered(kind)
        );
    }

    assert_refused_at_the_bound(
        &probed,
        &format!("{case}, after the replays"),
        kind,
        "PastTheBoundAgain",
        "another-fresh-token",
    )
    .await;
}
