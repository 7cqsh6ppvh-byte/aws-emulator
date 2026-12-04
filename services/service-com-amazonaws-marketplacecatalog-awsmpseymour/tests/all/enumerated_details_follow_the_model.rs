// SPDX-License-Identifier: CC0-1.0

//! Every value the MODEL publishes for an enumerated details member reaches the
//! `EntitySummary` member that reports it, end to end over HTTP.
//!
//! THE RULE: a details member the catalog reads to report it in an enumerated
//! `EntitySummary` member admits exactly the values of the enum the model has that member
//! target — so the catalog narrows no published set, and a value the published model
//! carries is applied and reported rather than failing the change set.
//!
//! The sets below are taken from the constants the crate renders FROM the model
//! (`crate::ops::types::<EnumName>_VALUES`, one per enumerated shape), not written out
//! here: a set stated a second time by hand is a set that can be stated two ways, and a
//! refreshed model moves only the rendered copy. So a value a refresh adds to one of these
//! enums is driven by this suite without the suite restating it. The first test names the
//! sets it drives, against the enums the model declares, so a rendered constant that
//! stopped following the model is caught too.
//!
//! The rows span the class the rule generalises over: every per-type summary the model
//! declares an enumerated member on, every enumerated member of each, every value of that
//! member's enum, and both the single-valued members and the one that is a LIST of such
//! values.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use service_com_amazonaws_marketplacecatalog_awsmpseymour::ops::types::{
    AMI_PRODUCT_VISIBILITY_STRING_VALUES, CONTAINER_PRODUCT_VISIBILITY_STRING_VALUES,
    DATA_PRODUCT_VISIBILITY_STRING_VALUES, EXPRESS_PRIVATE_OFFER_CONFIGURATION_STATE_STRING_VALUES,
    MACHINE_LEARNING_PRODUCT_VISIBILITY_STRING_VALUES, OFFER_CREATED_BY_SOURCE_STRING_VALUES,
    OFFER_SET_STATE_STRING_VALUES, OFFER_STATE_STRING_VALUES, OFFER_TARGETING_STRING_VALUES,
    OFFER_TARGET_AGREEMENT_INTENT_STRING_VALUES, RESALE_AUTHORIZATION_RESELLER_ROLE_STRING_VALUES,
    RESALE_AUTHORIZATION_STATUS_STRING_VALUES, SAA_S_PRODUCT_VISIBILITY_STRING_VALUES,
    SUBSIDIARY_AUTHORIZATION_STATUS_STRING_VALUES,
};
use service_com_amazonaws_marketplacecatalog_awsmpseymour::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The catalog every operation's `Catalog` member documents as its fixed value.
const CATALOG: &str = "AWSMarketplace";

/// A SigV4 credential scope naming this service's signing name (`aws-marketplace`), which
/// is what routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/aws-marketplace/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The five entity types whose summary calls the entity's name `ProductTitle`; every other
/// type's summary calls it `Name`.
const PRODUCT_TYPES: &[&str] = &[
    "AmiProduct",
    "ContainerProduct",
    "DataProduct",
    "MachineLearningProduct",
    "SaaSProduct",
];

/// The `ChangeStatus` values a change set's run has ENDED in: of the five the model
/// publishes (`smithy_query(query="shape", shape="ChangeStatus")` reports `APPLYING`,
/// `CANCELLED`, `FAILED`, `PREPARING`, `SUCCEEDED`), the three that are not a run still
/// under way.
const ENDED: &[&str] = &["CANCELLED", "FAILED", "SUCCEEDED"];

/// How long [`await_the_end_of_the_run`] keeps looking before it calls a run stuck:
/// generous room over the spans the implementation publishes, so a loaded or slow machine
/// still reaches the end of a run that is progressing.
const END_OF_RUN_DEADLINE: Duration = Duration::from_secs(60);

/// How long to wait between two looks at a change set that is still running.
const BETWEEN_LOOKS: Duration = Duration::from_millis(25);

/// One enumerated summary member under test: the entity type, the details member the value
/// is carried in, the pointer the summary reports it at, the values the MODEL publishes
/// for it (the constant the crate renders from the enum the member targets), and whether
/// the member is a LIST of such values.
struct EnumeratedMember {
    entity_type: &'static str,
    member: &'static str,
    pointer: &'static str,
    published: &'static [&'static str],
    is_list: bool,
}

/// Every enumerated member of every per-type summary the model declares one on, each with
/// the rendered value set of the enum it targets.
fn enumerated_members() -> Vec<EnumeratedMember> {
    let single = |entity_type, member, pointer, published| EnumeratedMember {
        entity_type,
        member,
        pointer,
        published,
        is_list: false,
    };
    vec![
        single(
            "Offer",
            "State",
            "/OfferSummary/State",
            OFFER_STATE_STRING_VALUES,
        ),
        EnumeratedMember {
            entity_type: "Offer",
            member: "Targeting",
            pointer: "/OfferSummary/Targeting",
            published: OFFER_TARGETING_STRING_VALUES,
            is_list: true,
        },
        single(
            "Offer",
            "TargetAgreementIntent",
            "/OfferSummary/TargetAgreementIntent",
            OFFER_TARGET_AGREEMENT_INTENT_STRING_VALUES,
        ),
        single(
            "Offer",
            "CreatedBySource",
            "/OfferSummary/CreatedBySource",
            OFFER_CREATED_BY_SOURCE_STRING_VALUES,
        ),
        single(
            "OfferSet",
            "State",
            "/OfferSetSummary/State",
            OFFER_SET_STATE_STRING_VALUES,
        ),
        single(
            "ResaleAuthorization",
            "Status",
            "/ResaleAuthorizationSummary/Status",
            RESALE_AUTHORIZATION_STATUS_STRING_VALUES,
        ),
        single(
            "ResaleAuthorization",
            "ResellerRole",
            "/ResaleAuthorizationSummary/ResellerRole",
            RESALE_AUTHORIZATION_RESELLER_ROLE_STRING_VALUES,
        ),
        single(
            "ExpressPrivateOfferConfiguration",
            "State",
            "/ExpressPrivateOfferConfigurationSummary/State",
            EXPRESS_PRIVATE_OFFER_CONFIGURATION_STATE_STRING_VALUES,
        ),
        single(
            "SubsidiaryAuthorization",
            "Status",
            "/SubsidiaryAuthorizationSummary/Status",
            SUBSIDIARY_AUTHORIZATION_STATUS_STRING_VALUES,
        ),
        single(
            "AmiProduct",
            "Visibility",
            "/AmiProductSummary/Visibility",
            AMI_PRODUCT_VISIBILITY_STRING_VALUES,
        ),
        single(
            "ContainerProduct",
            "Visibility",
            "/ContainerProductSummary/Visibility",
            CONTAINER_PRODUCT_VISIBILITY_STRING_VALUES,
        ),
        single(
            "DataProduct",
            "Visibility",
            "/DataProductSummary/Visibility",
            DATA_PRODUCT_VISIBILITY_STRING_VALUES,
        ),
        single(
            "MachineLearningProduct",
            "Visibility",
            "/MachineLearningProductSummary/Visibility",
            MACHINE_LEARNING_PRODUCT_VISIBILITY_STRING_VALUES,
        ),
        single(
            "SaaSProduct",
            "Visibility",
            "/SaaSProductSummary/Visibility",
            SAA_S_PRODUCT_VISIBILITY_STRING_VALUES,
        ),
    ]
}

/// One emulator: a router carrying only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The string at `pointer`, or the empty string when the member is absent.
    fn text(&self, pointer: &str) -> String {
        self.body
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The array at `pointer`, or an empty one.
    fn list(&self, pointer: &str) -> Vec<Value> {
        self.body
            .pointer(pointer)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }
}

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "catalog.marketplace.eu-west-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_EU_WEST_1);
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

/// Look again at change set `id` until its run has ENDED, which is the condition every row
/// below is judged on — never for a fixed span.
async fn await_the_end_of_the_run(router: &MultiServiceRouter, id: &str) -> Answer {
    let deadline = std::time::Instant::now() + END_OF_RUN_DEADLINE;
    loop {
        let described = call(
            router,
            "GET",
            &format!("/DescribeChangeSet?catalog={CATALOG}&changeSetId={id}"),
            None,
        )
        .await;
        let status = described.text("/Status");
        if ENDED.contains(&status.as_str()) {
            return described;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "change set {id:?} never ended its run: last status {status:?} with {:?}",
            described.body
        );
        tokio::time::sleep(BETWEEN_LOOKS).await;
    }
}

/// The change type that CREATES an entity of `entity_type`, as the catalog's change-type
/// catalogue names it.
fn create_change_type(entity_type: &str) -> &'static str {
    match entity_type {
        "Offer" => "CreateOffer",
        "ResaleAuthorization" => "CreateResaleAuthorization",
        _ => "CreateProduct",
    }
}

/// The details member an entity of `entity_type` carries its name in.
fn name_member(entity_type: &str) -> &'static str {
    if PRODUCT_TYPES.contains(&entity_type) {
        "ProductTitle"
    } else {
        "Name"
    }
}

/// The entities of `entity_type` the catalog holds, as `ListEntities` reports them.
async fn list_entities(router: &MultiServiceRouter, entity_type: &str) -> Vec<Value> {
    let answer = call(
        router,
        "POST",
        "/ListEntities",
        Some(json!({"Catalog": CATALOG, "EntityType": entity_type, "MaxResults": 50})),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "listing {entity_type} must answer a page, got {} with {:?}",
        answer.status, answer.body
    );
    answer.list("/EntitySummaryList")
}

/// RULE: the value set each enumerated summary member is judged by is the set of the enum
/// the MODEL has that member target.
///
/// The one member whose enum publishes more than the catalogue of this service's older
/// tests named is checked by name here, from the model
/// (`smithy_query(query="shape", shape="OfferTargetAgreementIntentString")` reports
/// `["Renew", "Amend"]`), alongside two sets the model declares differently sized so the
/// case is not about one member: `OfferTargetingString` (four values) and
/// `DataProductVisibilityString` (five, one more than the other products' visibility
/// enums).
#[test]
fn the_rendered_value_sets_are_the_enums_the_model_declares() {
    let sets: &[(&str, &[&str], &[&str])] = &[
        (
            "OfferTargetAgreementIntentString",
            OFFER_TARGET_AGREEMENT_INTENT_STRING_VALUES,
            &["Amend", "Renew"],
        ),
        (
            "OfferTargetingString",
            OFFER_TARGETING_STRING_VALUES,
            &["BuyerAccounts", "CountryCodes", "None", "ParticipatingPrograms"],
        ),
        (
            "DataProductVisibilityString",
            DATA_PRODUCT_VISIBILITY_STRING_VALUES,
            &["Draft", "Limited", "Public", "Restricted", "Unavailable"],
        ),
        (
            "SubsidiaryAuthorizationStatusString",
            SUBSIDIARY_AUTHORIZATION_STATUS_STRING_VALUES,
            &["Active", "Draft", "Restricted"],
        ),
    ];
    for (enumerated, rendered, declared) in sets {
        let mut sorted: Vec<&str> = rendered.to_vec();
        sorted.sort_unstable();
        assert_eq!(
            sorted, *declared,
            "case {enumerated:?}: the rendered set must be the values the model declares, \
             got {rendered:?}"
        );
    }
}

/// RULE: every value of that set is applied by a change set and reported in the summary
/// member, for every enumerated member of every per-type summary.
///
/// One change set per value, each creating an entity of its own, so no row's outcome
/// depends on another's; every run is then waited on by LOOKING for its end.
#[tokio::test]
async fn every_value_the_model_publishes_is_applied_and_reported() {
    let router = emulator();

    // (case, entity type, the name the details gave the entity, the pointer, the value the
    // summary has to report, the change set started for it)
    let mut started: Vec<(String, &'static str, String, &'static str, Value, String)> = Vec::new();
    for member in enumerated_members() {
        assert!(
            !member.published.is_empty(),
            "{}${} must publish a value set, got none",
            member.entity_type,
            member.member
        );
        for value in member.published {
            let held = if member.is_list {
                json!([value])
            } else {
                json!(value)
            };
            let name = format!("{}-{}-{value}", member.entity_type, member.member);
            let mut details = Map::new();
            details.insert(
                name_member(member.entity_type).to_string(),
                json!(name.clone()),
            );
            details.insert(member.member.to_string(), held.clone());
            let case = format!("{}${} = {value:?}", member.entity_type, member.member);
            let answer = call(
                &router,
                "POST",
                "/StartChangeSet",
                Some(json!({
                    "Catalog": CATALOG,
                    "ChangeSet": [{
                        "ChangeType": create_change_type(member.entity_type),
                        "Entity": {"Type": format!("{}@1.0", member.entity_type)},
                        "DetailsDocument": Value::Object(details),
                    }],
                })),
            )
            .await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: a value the model publishes must be accepted, got {} with {:?}",
                answer.status, answer.body
            );
            started.push((
                case,
                member.entity_type,
                name,
                member.pointer,
                held,
                answer.text("/ChangeSetId"),
            ));
        }
    }

    for (case, entity_type, name, pointer, value, change_set_id) in &started {
        let described = await_the_end_of_the_run(&router, change_set_id).await;
        assert_eq!(
            described.text("/Status"),
            "SUCCEEDED",
            "case {case:?}: a value the model publishes must be applied, got {:?}",
            described.body
        );
        let listed = list_entities(&router, entity_type).await;
        let summary = listed
            .iter()
            .find(|summary| summary.get("Name") == Some(&json!(name)))
            .unwrap_or_else(|| {
                panic!("case {case:?}: the applied entity named {name:?} must be listed")
            });
        assert_eq!(
            summary.pointer(pointer),
            Some(value),
            "case {case:?}: the summary must report the applied value at {pointer}, got \
             {summary:?}"
        );
    }
}
