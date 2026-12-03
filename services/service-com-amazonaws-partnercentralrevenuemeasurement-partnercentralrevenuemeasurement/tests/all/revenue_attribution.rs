// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the revenue-attribution slice, driven over this
//! service's own `rpcv2Cbor` wire protocol through the same `MultiServiceRouter`
//! the production emulator dispatches with.
//!
//! Two rules are under test here, each asserted over a SET of inputs rather than
//! one recorded call:
//!
//! 1. ROUTING AND ENVELOPE. `rpcv2Cbor` names its target service in the request
//!    URI, so every request addressed `POST
//!    /service/PartnerCentralRevenueMeasurement/operation/{Operation}` with a
//!    SigV4-family credential is served by this service in its own CBOR envelope
//!    — including a credential the framework's routing-key resolver reads no
//!    service out of (a SigV4A header or presign scope, which carries no Region
//!    field), which is what a SigV4A-signing client sends. A URI naming ANOTHER
//!    service's shape, and a request presenting no credential at all, are still
//!    claimed by nobody; and a claimed request is still authenticated, so with
//!    request authentication on it is refused unless its signature verifies.
//! 2. THE REVENUE-ATTRIBUTION PLANE. A create is observable by the next get and
//!    list, an update appends a revision the next read reports (with the previous
//!    one still readable), and every read or update addressed to a well-formed
//!    identifier the catalog does not hold is refused `404`
//!    `ResourceNotFoundException`.

use service_com_amazonaws_partnercentralrevenuemeasurement_partnercentralrevenuemeasurement as prm;

use crate::cbor_request::{request_body, texts, Cbor};
use crate::prm_calls::{attribution_arn, Answer, Emulator, Routing, SERVICE_SHAPE};
use prm::ops::types::{
    CreateRevenueAttributionInput, CreateRevenueAttributionOutput,
    GetRevenueAttributionAllocationInput, GetRevenueAttributionInput, GetRevenueAttributionOutput,
    ListRevenueAttributionAllocationsInput, ListRevenueAttributionAllocationsOutput,
    ListRevenueAttributionsInput, ListRevenueAttributionsOutput, Tag,
    UpdateRevenueAttributionInput, UpdateRevenueAttributionOutput,
    CREATE_REVENUE_ATTRIBUTION_INPUT_SCHEMA, GET_REVENUE_ATTRIBUTION_ALLOCATION_INPUT_SCHEMA,
    GET_REVENUE_ATTRIBUTION_INPUT_SCHEMA, LIST_REVENUE_ATTRIBUTIONS_INPUT_SCHEMA,
    LIST_REVENUE_ATTRIBUTION_ALLOCATIONS_INPUT_SCHEMA, UPDATE_REVENUE_ATTRIBUTION_INPUT_SCHEMA,
};

/// The catalog the suite works in.
const CATALOG: &str = "Sandbox";

/// Two well-formed `RevenueAttributionIdentifier`s no catalog holds, one in each
/// of the two forms the member's `@pattern` admits
/// (`^(arn:…:catalog/[a-zA-Z]+/revenue-attribution/ra-[a-z0-9]{13}|ra-[a-z0-9]{13})$`).
fn missing_identifiers() -> Vec<String> {
    vec![
        "ra-0f3ab9c7d5e21".to_string(),
        attribution_arn(CATALOG, "ra-7c1d4e9b2a60f"),
    ]
}

/// The domain calls this suite makes, on the crate's one `rpcv2Cbor` client
/// (`crate::prm_calls`).
impl Emulator {
    async fn create(&self, input: &CreateRevenueAttributionInput) -> Answer {
        self.call(
            "CreateRevenueAttribution",
            CREATE_REVENUE_ATTRIBUTION_INPUT_SCHEMA,
            input,
        )
        .await
    }
    async fn get(&self, input: &GetRevenueAttributionInput) -> Answer {
        self.call(
            "GetRevenueAttribution",
            GET_REVENUE_ATTRIBUTION_INPUT_SCHEMA,
            input,
        )
        .await
    }

    async fn update(&self, input: &UpdateRevenueAttributionInput) -> Answer {
        self.call(
            "UpdateRevenueAttribution",
            UPDATE_REVENUE_ATTRIBUTION_INPUT_SCHEMA,
            input,
        )
        .await
    }

    /// `ListRevenueAttributions`, whose `Identifiers` filter is a list of
    /// SCALARS and so is built directly — see `crate::cbor_request`.
    async fn list(&self, entries: Vec<(&str, Cbor)>) -> Answer {
        self.call_entries("ListRevenueAttributions", entries).await
    }

    /// `ListRevenueAttributions` through the generated serializer, for a request
    /// carrying a member the hand-built body cannot express (`MaxResults` is an
    /// integer).
    async fn list_typed(&self, input: &ListRevenueAttributionsInput) -> Answer {
        self.call(
            "ListRevenueAttributions",
            LIST_REVENUE_ATTRIBUTIONS_INPUT_SCHEMA,
            input,
        )
        .await
    }

    async fn list_attribution_allocations(&self, input: &ListRevenueAttributionAllocationsInput) -> Answer {
        self.call(
            "ListRevenueAttributionAllocations",
            LIST_REVENUE_ATTRIBUTION_ALLOCATIONS_INPUT_SCHEMA,
            input,
        )
        .await
    }

    async fn get_attribution_allocation(&self, input: &GetRevenueAttributionAllocationInput) -> Answer {
        self.call(
            "GetRevenueAttributionAllocation",
            GET_REVENUE_ATTRIBUTION_ALLOCATION_INPUT_SCHEMA,
            input,
        )
        .await
    }

    /// One stored attribution named `name`, and the create's own answer.
    ///
    /// Every write carries a `ClientToken`, which this service requires on a
    /// mutating request (see `tests/all/input_refusals.rs`), and each one is
    /// distinct so no create replays another's.
    async fn stored(&self, name: &str) -> CreateRevenueAttributionOutput {
        let answer = self
            .create(&CreateRevenueAttributionInput {
                catalog: CATALOG.to_string(),
                client_token: Some(format!("token-{}", name.replace(' ', "-"))),
                name: name.to_string(),
                tenancy_model: "SINGLE_TENANT".to_string(),
                ..Default::default()
            })
            .await;
        answer.ok(name)
    }
}

/// The message AWS words a miss with on an operation that ADDRESSES one
/// attribution by its own identifier.
fn not_found_message(identifier: &str) -> String {
    format!("We couldn't find revenue attribution '{identifier}'. Verify the ID and try again.")
}

/// The message AWS words a miss with on `ListRevenueAttributions`, which
/// REFERENCES the attribution in its `Identifiers` filter.
fn missing_message(identifier: &str) -> String {
    format!("Revenue attribution {identifier} doesn't exist. Verify the ID and try again.")
}

/// RULE 1, the positive half: a request whose `rpcv2Cbor` URI names this service
/// is served by it in its own envelope, whichever SigV4-family credential the
/// caller presented — including one the framework's routing-key resolver reads no
/// service out of.
///
/// One row per routing form and per operation: the answer is this service's own
/// modelled `ResourceNotFoundException`, in a decodable CBOR body, never the
/// router's awsJson `UnknownService` refusal.
#[tokio::test]
async fn every_rpcv2_cbor_request_naming_this_service_is_served_in_its_own_envelope() {
    let emulator = Emulator::new();
    let identifier = &missing_identifiers()[0];
    let get_body = |identifier: &str| {
        vec![
            ("Catalog", Cbor::text(CATALOG)),
            ("Identifier", Cbor::text(identifier)),
        ]
    };
    for routing in [
        Routing::SignedScope,
        Routing::SigV4a,
        Routing::PresignedSigV4a,
    ] {
        for operation in [
            "GetRevenueAttribution",
            "UpdateRevenueAttribution",
            "ListRevenueAttributions",
        ] {
            let case = format!("{routing:?}/{operation}");
            let entries = match operation {
                "ListRevenueAttributions" => vec![
                    ("Catalog", Cbor::text(CATALOG)),
                    ("Identifiers", texts(&[identifier.as_str()])),
                ],
                "UpdateRevenueAttribution" => {
                    let mut entries = get_body(identifier);
                    entries.push(("Revision", Cbor::text("1")));
                    // A write of this service carries an idempotency token.
                    entries.push(("ClientToken", Cbor::text("token-routing")));
                    entries
                }
                _ => get_body(identifier),
            };
            let answer = emulator
                .dispatch_as(SERVICE_SHAPE, operation, request_body(entries), routing)
                .await;
            let message = if operation == "ListRevenueAttributions" {
                missing_message(identifier)
            } else {
                not_found_message(identifier)
            };
            answer.is_error_saying(&case, 404, "ResourceNotFoundException", &message);
        }
    }
}

/// RULE 1, the negative half: this service claims neither a URI naming ANOTHER
/// service's shape nor a request that presents no SigV4-family credential at all,
/// so each reaches nobody and the router answers its own `UnknownService`
/// refusal — the claim narrows to the requests the protocol addresses to THIS
/// service on a credential the resolver could not read.
#[tokio::test]
async fn a_uri_naming_another_service_or_a_request_with_no_credential_is_not_claimed() {
    let emulator = Emulator::new();
    let identifier = &missing_identifiers()[0];
    let rows = [
        ("PartnerCentralChannel", Routing::SigV4a),
        ("AWSPartnerDemandGenerator", Routing::SigV4a),
        // This service's own URI, presented with no credential of any kind.
        (SERVICE_SHAPE, Routing::Unattributed),
    ];
    for (service, routing) in rows {
        let case = format!("{service}/{routing:?}");
        let answer = emulator
            .dispatch_as(
                service,
                "GetRevenueAttribution",
                request_body(vec![
                    ("Catalog", Cbor::text(CATALOG)),
                    ("Identifier", Cbor::text(identifier)),
                ]),
                routing,
            )
            .await;
        assert_eq!(
            answer.status, 404,
            "case {case:?}: expected the router's 404 for a request nothing serves, got {} \
             with body {}",
            answer.status,
            answer.render()
        );
        assert!(
            answer.mentions("UnknownService"),
            "case {case:?}: expected the router's UnknownService refusal, got {}",
            answer.render()
        );
    }
}

/// RULE 1, the control it does not touch: claiming is not authentication. With
/// request authentication ON, a claimed request whose signature the emulator
/// cannot verify is REFUSED — in this service's own CBOR envelope rather than
/// the router's awsJson one, which is the whole of what the claim changes.
#[tokio::test]
async fn a_claimed_request_is_still_authenticated_when_authentication_is_on() {
    let emulator = Emulator::with_authentication(true);
    let identifier = &missing_identifiers()[0];
    for routing in [Routing::SignedScope, Routing::SigV4a] {
        let case = format!("{routing:?} under authentication");
        let answer = emulator
            .dispatch_as(
                SERVICE_SHAPE,
                "GetRevenueAttribution",
                request_body(vec![
                    ("Catalog", Cbor::text(CATALOG)),
                    ("Identifier", Cbor::text(identifier)),
                ]),
                routing,
            )
            .await;
        assert_ne!(
            answer.status, 200,
            "case {case:?}: a request the emulator cannot verify must not be served, got {} \
             with body {}",
            answer.status,
            answer.render()
        );
        assert!(
            answer.mentions("AccessDenied"),
            "case {case:?}: expected the framework's credential refusal, got {} with body {}",
            answer.status,
            answer.render()
        );
        answer.decodable_cbor(&case);
    }
}

/// RULE 2: a create is observable by the next get, in either form of the
/// identifier, and every member the get answers is read off the stored record.
#[tokio::test]
async fn a_created_attribution_reads_back_through_get() {
    let emulator = Emulator::new();
    let created: CreateRevenueAttributionOutput = emulator
        .create(&CreateRevenueAttributionInput {
            catalog: CATALOG.to_string(),
            client_token: Some("token-read-back".to_string()),
            name: "measured revenue".to_string(),
            description: Some("the first revision".to_string()),
            tenancy_model: "MULTI_TENANT".to_string(),
            product_identifier: Some("prod-abc123def4567".to_string()),
            tags: Some(vec![Tag {
                key: "team".to_string(),
                value: "measurement".to_string(),
            }]),
            ..Default::default()
        })
        .await
        .ok("create");
    assert!(
        created.id.starts_with("ra-") && created.id.len() == 16,
        "case \"create\": expected a minted ra- identifier, got {:?}",
        created.id
    );
    assert_eq!(
        created.revision.as_deref(),
        Some("1"),
        "case \"create\": expected the create to write revision 1, got {:?}",
        created.revision
    );

    // Both forms of the identifier address the same record: the short id the
    // create minted, and the ARN the create answered with.
    for identifier in [created.id.clone(), created.arn.clone()] {
        let got: GetRevenueAttributionOutput = emulator
            .get(&GetRevenueAttributionInput {
                catalog: CATALOG.to_string(),
                identifier: identifier.clone(),
                ..Default::default()
            })
            .await
            .ok(&identifier);
        assert_eq!(
            (
                got.id.as_str(),
                got.arn.as_str(),
                got.catalog.as_str(),
                got.name.as_deref(),
                got.description.as_deref(),
                got.tenancy_model.as_str(),
                got.revision.as_deref(),
                got.latest_revision.as_deref(),
            ),
            (
                created.id.as_str(),
                created.arn.as_str(),
                CATALOG,
                Some("measured revenue"),
                Some("the first revision"),
                "MULTI_TENANT",
                Some("1"),
                Some("1"),
            ),
            "case {identifier:?}: the get must answer the stored record, got {got:?}"
        );
        assert_eq!(
            got.marketplace_product
                .as_ref()
                .and_then(|product| product.product_id.as_deref()),
            Some("prod-abc123def4567"),
            "case {identifier:?}: expected the stored product id, got {:?}",
            got.marketplace_product
        );
        // No allocation exists until the allocations task writes one, so the
        // derived counts are zero and the effective window is absent.
        assert_eq!(
            (
                got.total_revenue_attribution_allocation_count,
                got.total_active_revenue_attribution_allocation_count,
                got.effective_from.as_deref(),
                got.effective_until.as_deref(),
            ),
            (Some(0), Some(0), None, None),
            "case {identifier:?}: expected the derived allocation members of an attribution with \
             no allocation, got {got:?}"
        );
    }
}

/// RULE 2: every read and update addressed to a well-formed identifier the
/// catalog does not hold is refused `404 ResourceNotFoundException`, naming the
/// identifier the request sent.
///
/// One row per operation and per form of the identifier, and a row for an
/// identifier stored in the OTHER catalog — the two catalogs are separate
/// namespaces.
#[tokio::test]
async fn an_identifier_the_catalog_does_not_hold_is_refused_not_found() {
    let emulator = Emulator::new();
    let stored = emulator.stored("in the sandbox catalog").await;
    let mut identifiers = missing_identifiers();
    identifiers.push(stored.id.clone());
    for identifier in identifiers {
        // The stored attribution lives in `Sandbox`; every row below asks the
        // `AWS` catalog, which holds nothing.
        let catalog = if identifier == stored.id {
            "AWS"
        } else {
            CATALOG
        };
        let message = not_found_message(&identifier);

        let case = format!("GetRevenueAttribution/{identifier}");
        emulator
            .get(&GetRevenueAttributionInput {
                catalog: catalog.to_string(),
                identifier: identifier.clone(),
                ..Default::default()
            })
            .await
            .is_error_saying(&case, 404, "ResourceNotFoundException", &message);

        let case = format!("UpdateRevenueAttribution/{identifier}");
        emulator
            .update(&UpdateRevenueAttributionInput {
                catalog: catalog.to_string(),
                // A write of this service carries an idempotency token; this one
                // is never recorded, because every call below is refused.
                client_token: Some("token-missing".to_string()),
                identifier: identifier.clone(),
                revision: "1".to_string(),
                description: Some("never written".to_string()),
                ..Default::default()
            })
            .await
            .is_error_saying(&case, 404, "ResourceNotFoundException", &message);

        let case = format!("ListRevenueAttributionAllocations/{identifier}");
        emulator
            .list_attribution_allocations(&ListRevenueAttributionAllocationsInput {
                catalog: catalog.to_string(),
                revenue_attribution_identifier: identifier.clone(),
                ..Default::default()
            })
            .await
            .is_error_saying(&case, 404, "ResourceNotFoundException", &message);

        let case = format!("GetRevenueAttributionAllocation/{identifier}");
        emulator
            .get_attribution_allocation(&GetRevenueAttributionAllocationInput {
                catalog: catalog.to_string(),
                revenue_attribution_identifier: identifier.clone(),
                revenue_attribution_allocation_id: "alloc-0a1b2c3d4e5f6".to_string(),
                ..Default::default()
            })
            .await
            .is_error_saying(&case, 404, "ResourceNotFoundException", &message);

        let case = format!("ListRevenueAttributions/{identifier}");
        emulator
            .list(vec![
                ("Catalog", Cbor::text(catalog)),
                ("Identifiers", texts(&[identifier.as_str()])),
            ])
            .await
            .is_error_saying(
                &case,
                404,
                "ResourceNotFoundException",
                &missing_message(&identifier),
            );
    }
}

/// RULE 2: an update appends a revision — the next read reports it, the previous
/// revision is still readable, and a `Revision` that is not the current one is
/// refused `409 ConflictException`.
#[tokio::test]
async fn an_update_appends_a_revision_the_next_read_reports() {
    let emulator = Emulator::new();
    let created = emulator.stored("revised").await;

    // A stale revision is the optimistic concurrency check: `1` is current, so
    // every other value conflicts.
    for stale in ["2", "7"] {
        let answer = emulator
            .update(&UpdateRevenueAttributionInput {
                catalog: CATALOG.to_string(),
                client_token: Some(format!("token-stale-{stale}")),
                identifier: created.id.clone(),
                revision: stale.to_string(),
                description: Some("not written".to_string()),
                ..Default::default()
            })
            .await;
        answer.is_error_saying(
            &format!("stale revision {stale}"),
            409,
            "ConflictException",
            "REVISION_MISMATCH",
        );
    }

    let updated: UpdateRevenueAttributionOutput = emulator
        .update(&UpdateRevenueAttributionInput {
            catalog: CATALOG.to_string(),
            client_token: Some("token-second-revision".to_string()),
            identifier: created.id.clone(),
            revision: "1".to_string(),
            description: Some("the second revision".to_string()),
            ..Default::default()
        })
        .await
        .ok("update");
    assert_eq!(
        (
            updated.id.as_str(),
            updated.description.as_deref(),
            updated.latest_revision.as_deref(),
        ),
        (
            created.id.as_str(),
            Some("the second revision"),
            Some("2"),
        ),
        "case \"update\": expected the update to answer the revision it wrote, got {updated:?}"
    );

    // Each revision reads back as it was written, and a revision the attribution
    // never reached names nothing. The create carried no description, so revision
    // 1 holds none.
    let rows = [
        (None, Some("the second revision"), "2"),
        (Some("2"), Some("the second revision"), "2"),
        (Some("1"), None, "1"),
    ];
    for (revision, description, reported) in rows {
        let case = format!("get at revision {revision:?}");
        let got: GetRevenueAttributionOutput = emulator
            .get(&GetRevenueAttributionInput {
                catalog: CATALOG.to_string(),
                identifier: created.id.clone(),
                revision: revision.map(str::to_string),
            })
            .await
            .ok(&case);
        assert_eq!(
            (got.revision.as_deref(), got.latest_revision.as_deref()),
            (Some(reported), Some("2")),
            "case {case:?}: expected the revision read and the latest one, got {got:?}"
        );
        assert_eq!(
            got.description.as_deref(),
            description,
            "case {case:?}: expected the description of revision {reported}, got {:?}",
            got.description
        );
    }
    emulator
        .get(&GetRevenueAttributionInput {
            catalog: CATALOG.to_string(),
            identifier: created.id.clone(),
            revision: Some("3".to_string()),
        })
        .await
        .is_error_saying(
            "get at an unreached revision",
            404,
            "ResourceNotFoundException",
            "We couldn't find revision 3 of revenue attribution",
        );
}

/// RULE 2: the list reports the attributions the store holds in this catalog,
/// filtered by `Identifiers` and paged by `MaxResults`.
#[tokio::test]
async fn the_list_reports_the_stored_attributions() {
    let emulator = Emulator::new();
    let mut ids: Vec<String> = Vec::new();
    for name in ["first", "second", "third"] {
        ids.push(emulator.stored(name).await.id);
    }

    let all: ListRevenueAttributionsOutput = emulator
        .list(vec![("Catalog", Cbor::text(CATALOG))])
        .await
        .ok("every attribution");
    assert_eq!(
        all.revenue_attribution_summaries
            .as_ref()
            .map(|summaries| summaries
                .iter()
                .filter_map(|summary| summary.id.clone())
                .collect::<Vec<String>>()),
        Some(ids.clone()),
        "case \"every attribution\": expected every stored id in creation order, got {:?}",
        all.revenue_attribution_summaries
    );

    // One row per page size: the page holds that many ids and `NextToken` names
    // the next one.
    for size in [1usize, 2, 3] {
        let case = format!("MaxResults {size}");
        let page: ListRevenueAttributionsOutput = emulator
            .list_typed(&ListRevenueAttributionsInput {
                catalog: CATALOG.to_string(),
                max_results: Some(i32::try_from(size).expect("a page size")),
                ..Default::default()
            })
            .await
            .ok(&case);
        let returned: Vec<String> = page
            .revenue_attribution_summaries
            .iter()
            .flatten()
            .filter_map(|summary| summary.id.clone())
            .collect();
        assert_eq!(
            returned,
            ids[..size],
            "case {case:?}: expected the first {size} ids, got {returned:?}"
        );
        assert_eq!(
            page.next_token.as_deref(),
            ids.get(size).map(String::as_str),
            "case {case:?}: expected the next page's first id as NextToken, got {:?}",
            page.next_token
        );
    }

    // The `Identifiers` filter keeps exactly the attributions it names.
    let filtered: ListRevenueAttributionsOutput = emulator
        .list(vec![
            ("Catalog", Cbor::text(CATALOG)),
            ("Identifiers", texts(&[ids[1].as_str()])),
        ])
        .await
        .ok("one identifier");
    assert_eq!(
        filtered
            .revenue_attribution_summaries
            .iter()
            .flatten()
            .filter_map(|summary| summary.id.clone())
            .collect::<Vec<String>>(),
        vec![ids[1].clone()],
        "case \"one identifier\": expected only the named attribution, got {:?}",
        filtered.revenue_attribution_summaries
    );

    // A catalog that holds nothing answers with the empty page, present rather
    // than absent.
    let empty: ListRevenueAttributionsOutput = emulator
        .list(vec![("Catalog", Cbor::text("AWS"))])
        .await
        .ok("the other catalog");
    assert!(
        empty
            .revenue_attribution_summaries
            .as_ref()
            .is_some_and(|summaries| summaries.is_empty()),
        "case \"the other catalog\": expected the empty page, got {:?}",
        empty.revenue_attribution_summaries
    );
}

/// RULE 2: the allocation reads answer out of the attribution's own allocation
/// store — which no operation fills yet (`StartRevenueAttributionAllocationsTask`
/// is still a scaffold stub), so the list is empty and every allocation id is
/// not found.
#[tokio::test]
async fn the_allocation_reads_report_the_attribution_s_own_allocations() {
    let emulator = Emulator::new();
    let created = emulator.stored("no allocations yet").await;

    let page: ListRevenueAttributionAllocationsOutput = emulator
        .list_attribution_allocations(&ListRevenueAttributionAllocationsInput {
            catalog: CATALOG.to_string(),
            revenue_attribution_identifier: created.id.clone(),
            ..Default::default()
        })
        .await
        .ok("list allocations");
    assert!(
        page.revenue_attribution_allocation_summaries.is_empty()
            && page.next_token.is_none(),
        "case \"list allocations\": expected the empty page an attribution with no allocation \
         holds, got {page:?}"
    );

    for allocation_id in ["alloc-0a1b2c3d4e5f6", "alloc-ffffffffffff0"] {
        emulator
            .get_attribution_allocation(&GetRevenueAttributionAllocationInput {
                catalog: CATALOG.to_string(),
                revenue_attribution_identifier: created.id.clone(),
                revenue_attribution_allocation_id: allocation_id.to_string(),
                ..Default::default()
            })
            .await
            .is_error_saying(
                allocation_id,
                404,
                "ResourceNotFoundException",
                &format!(
                    "We couldn't find revenue attribution allocation '{allocation_id}'. Verify \
                     the ID and try again."
                ),
            );
    }
}

/// RULE 2: the create is `@idempotent` — the same `ClientToken` answers with the
/// attribution it already minted, and the same token with different parameters
/// conflicts.
#[tokio::test]
async fn a_replayed_client_token_answers_with_the_attribution_it_minted() {
    let emulator = Emulator::new();
    let request = CreateRevenueAttributionInput {
        catalog: CATALOG.to_string(),
        client_token: Some("token-0001".to_string()),
        name: "idempotent".to_string(),
        tenancy_model: "SINGLE_TENANT".to_string(),
        ..Default::default()
    };
    let first: CreateRevenueAttributionOutput = emulator.create(&request).await.ok("first");
    let replay: CreateRevenueAttributionOutput = emulator.create(&request).await.ok("replay");
    assert_eq!(
        (replay.id.as_str(), replay.revision.as_deref()),
        (first.id.as_str(), first.revision.as_deref()),
        "case \"replay\": expected the attribution the first call minted, got {replay:?}"
    );

    let changed = CreateRevenueAttributionInput {
        name: "something else".to_string(),
        ..request.clone()
    };
    emulator.create(&changed).await.is_error_saying(
        "token reused with different parameters",
        409,
        "ConflictException",
        "CONFLICT_CLIENT_TOKEN",
    );

    // A second create with a DIFFERENT token is a second attribution, not a
    // conflict: the identifier is minted by the service.
    let second: CreateRevenueAttributionOutput = emulator
        .create(&CreateRevenueAttributionInput {
            client_token: Some("token-0002".to_string()),
            ..request
        })
        .await
        .ok("another token");
    assert_ne!(
        second.id, first.id,
        "case \"another token\": expected a second attribution, got the first one's id {:?}",
        second.id
    );
}
