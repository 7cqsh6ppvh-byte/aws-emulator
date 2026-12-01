// SPDX-License-Identifier: CC0-1.0

//! The rule this suite pins: **an ARN-carrying member of an inference request references a
//! resource only when its value names one — the member's own resource type, the account
//! that owns the resource, and a non-empty resource id after the type** — so a value whose
//! resource part stops at the type (`…:campaign/`, `…:campaign:`, `…:campaign`), and one
//! that names no account (`…:us-west-2::campaign/c`), identify no resource at all and are
//! refused `InvalidInputException` (HTTP 400, in `x-amzn-errortype` and in the body's
//! `__type`) with an invalid-ARN sentence, BEFORE the registry's existence lookup runs.
//!
//! That refusal is DISTINCT from the one a complete reference the registry does not hold
//! earns (`<arn> does not exist or is not active yet.`): both carry the same code and
//! status, so the message is the only observable, and only the second describes a condition
//! that can change by itself — a create the caller is waiting for. A value that names no
//! resource can never resolve, so reporting it that way tells a client to poll for
//! something that will never arrive.
//!
//! WHICH invalid-ARN sentence depends on what the value fails to be:
//!
//! * a value that does not CLAIM to be a resource of the member's kind — another resource
//!   type, no owning account — is reported with that kind (`The given <kind> ARN is
//!   invalid: <arn>`) by EVERY operation;
//! * a value that claims one but names no resource id is reported in the operation's own
//!   wording: `GetActionRecommendations` names the member's kind, `GetRecommendations` and
//!   `GetPersonalizedRanking` state the unqualified `The given ARN is invalid: <arn>`.
//!
//! (`arn_resource_type.rs` owns the rows for a value whose resource TYPE names another
//! kind.)
//!
//! What is NOT part of the rule, and is asserted here so the gate cannot drift into it: the
//! partition and the Region a reference names. Those two and the account are this suite's
//! other half, and what its name is about: WHERE a reference points decides whether it names
//! a resource only through the account. A campaign ARN of another Region is a reference this
//! registry simply does not hold, so it earns the existence refusal — the same answer as one
//! of the served Region that was never created — and an endpoint resolves a reference it
//! holds whatever Region the request was signed for.
//!
//! The table spans what the rule generalises over: every operation, every member that
//! references a registry resource (`campaignArn`, `recommenderArn`, `filterArn` and a
//! promotion's own `filterArn`), both resource-part forms AWS writes (`<type>/<id>` and
//! `<type>:<id>`) plus the form carrying no separator at all, the account segment, and the
//! Region the request is served in. The recorded cases from the issue — a campaign ARN that
//! stops after `campaign/`, and one carrying no account — are two rows of it.

use serde_json::{json, Value};

use service_com_amazonaws_personalizeruntime_amazonpersonalizeruntime::state::{
    self as registry, Campaign, RecipeType, Recommender,
};

use crate::support::{
    actions, items, Emulator, ACCOUNT, ACTION_RECOMMENDATIONS, PERSONALIZE_RANKING,
    RECOMMENDATIONS, REGION,
};

/// How many entries the seeded catalogs hold.
const CATALOG_SIZE: usize = 6;

/// The name every seeded resource carries, so a value under test differs from a resolvable
/// one only in the part the row varies.
const NAME: &str = "locality";

/// An expression `registry::register_filter` accepts, so only the ARN decides a row.
const FILTER_EXPRESSION: &str = "INCLUDE ItemID WHERE Items.YEAR >= 1900";

/// The ARN of the resource of type `kind` named `name` in `region`, as the sibling control
/// plane mints one (`arn:aws:personalize:<region>:<account>:<type>/<name>` —
/// `campaign_arn` / `filter_arn` in
/// `services/service-com-amazonaws-personalize-amazonpersonalize/src/state/pipeline.rs`).
fn arn(region: &str, kind: &str, name: &str) -> String {
    format!("arn:aws:personalize:{region}:{ACCOUNT}:{kind}/{name}")
}

/// The sentence an operation that names the member's resource kind states.
fn kind_qualified(kind: &str, given: &str) -> String {
    format!("The given {kind} ARN is invalid: {given}")
}

/// The sentence the two operations that do not name the kind state.
fn unqualified(given: &str) -> String {
    format!("The given ARN is invalid: {given}")
}

/// The sentence a COMPLETE reference the registry does not hold earns.
fn unresolvable(arn: &str) -> String {
    format!("{arn} does not exist or is not active yet.")
}

/// An emulator holding one resource of each kind in `region`, so a row that varies only
/// the member under test leaves everything else resolvable.
fn seeded_in(region: &str) -> Emulator {
    let emulator = Emulator::new();
    seed(&emulator, region);
    emulator
}

/// Register one resource of each kind in `region` on `emulator`'s shared engine.
fn seed(emulator: &Emulator, region: &str) {
    let engine = &*emulator.engine;
    assert!(
        registry::register_campaign(
            engine,
            Campaign::new(
                arn(region, "campaign", NAME),
                NAME,
                RecipeType::UserPersonalization,
                items(CATALOG_SIZE)
            )
        ),
        "case {region}: the campaign seam must register the user-personalization campaign"
    );
    assert!(
        registry::register_campaign(
            engine,
            Campaign::new(
                arn(region, "campaign", "ranking"),
                "ranking",
                RecipeType::PersonalizedRanking,
                items(CATALOG_SIZE)
            )
        ),
        "case {region}: the campaign seam must register the ranking campaign"
    );
    assert!(
        registry::register_campaign(
            engine,
            Campaign::new_actions(
                arn(region, "campaign", "actions"),
                "actions",
                actions(CATALOG_SIZE)
            )
        ),
        "case {region}: the campaign seam must register the actions campaign"
    );
    assert!(
        registry::register_recommender(
            engine,
            Recommender::new(
                arn(region, "recommender", NAME),
                NAME,
                "Top picks for you",
                items(CATALOG_SIZE)
            )
        ),
        "case {region}: the recommender seam must register the recommender"
    );
    assert_eq!(
        registry::register_filter(engine, arn(region, "filter", NAME), FILTER_EXPRESSION),
        Ok(true),
        "case {region}: the filter seam must register the Items filter"
    );
    assert_eq!(
        registry::register_filter(
            engine,
            arn(region, "filter", "actions"),
            "INCLUDE ActionID WHERE Actions.CHANNEL IN (\"App\", \"Email\")"
        ),
        Ok(true),
        "case {region}: the filter seam must register the Actions filter"
    );
}

/// How a request carries the value under test in one member, with every other member
/// resolvable in `region`.
type Build = fn(&str, &str) -> Value;

/// One ARN-carrying member of this service.
struct ArnMember {
    /// How the member reads in a case name.
    case: &'static str,
    /// The operation's modelled route.
    route: &'static str,
    /// The resource kind this member references, as a kind-qualified refusal names it.
    kind: &'static str,
    /// Whether the operation serving this member names the kind in its refusal of a value
    /// that references no resource.
    names_the_kind: bool,
    /// A request carrying `value` in that member, served in `region`.
    build: Build,
}

impl ArnMember {
    /// The sentence this member's operation refuses `value` with.
    fn expected(&self, value: &str) -> String {
        if self.names_the_kind {
            kind_qualified(self.kind, value)
        } else {
            unqualified(value)
        }
    }
}

fn recommendations_campaign(value: &str, _region: &str) -> Value {
    json!({ "campaignArn": value, "userId": "user-1", "numResults": 3 })
}

fn recommendations_recommender(value: &str, _region: &str) -> Value {
    json!({ "recommenderArn": value, "userId": "user-1" })
}

fn recommendations_filter(value: &str, region: &str) -> Value {
    json!({
        "campaignArn": arn(region, "campaign", NAME),
        "userId": "user-1",
        "filterArn": value,
    })
}

fn recommendations_promotion_filter(value: &str, region: &str) -> Value {
    json!({
        "campaignArn": arn(region, "campaign", NAME),
        "userId": "user-1",
        "promotions": [{ "name": "promo", "percentPromotedItems": 50, "filterArn": value }],
    })
}

fn ranking_campaign(value: &str, _region: &str) -> Value {
    json!({ "campaignArn": value, "userId": "user-1", "inputList": ["item-1", "item-2"] })
}

fn ranking_filter(value: &str, region: &str) -> Value {
    json!({
        "campaignArn": arn(region, "campaign", "ranking"),
        "userId": "user-1",
        "inputList": ["item-1", "item-2"],
        "filterArn": value,
    })
}

fn action_campaign(value: &str, _region: &str) -> Value {
    json!({ "campaignArn": value, "userId": "user-1", "numResults": 2 })
}

fn action_filter(value: &str, region: &str) -> Value {
    json!({
        "campaignArn": arn(region, "campaign", "actions"),
        "userId": "user-1",
        "filterArn": value,
    })
}

/// Every member of this service that references a registry resource, on every operation
/// that takes it, with the wording that operation refuses a value naming no resource in.
fn arn_members() -> Vec<ArnMember> {
    vec![
        ArnMember {
            case: "GetRecommendations campaignArn",
            route: RECOMMENDATIONS,
            kind: "campaign",
            names_the_kind: false,
            build: recommendations_campaign,
        },
        ArnMember {
            case: "GetRecommendations recommenderArn",
            route: RECOMMENDATIONS,
            kind: "recommender",
            names_the_kind: false,
            build: recommendations_recommender,
        },
        ArnMember {
            case: "GetRecommendations filterArn",
            route: RECOMMENDATIONS,
            kind: "filter",
            names_the_kind: false,
            build: recommendations_filter,
        },
        ArnMember {
            case: "GetRecommendations promotions[0].filterArn",
            route: RECOMMENDATIONS,
            kind: "filter",
            names_the_kind: false,
            build: recommendations_promotion_filter,
        },
        ArnMember {
            case: "GetPersonalizedRanking campaignArn",
            route: PERSONALIZE_RANKING,
            kind: "campaign",
            names_the_kind: false,
            build: ranking_campaign,
        },
        ArnMember {
            case: "GetPersonalizedRanking filterArn",
            route: PERSONALIZE_RANKING,
            kind: "filter",
            names_the_kind: false,
            build: ranking_filter,
        },
        ArnMember {
            case: "GetActionRecommendations campaignArn",
            route: ACTION_RECOMMENDATIONS,
            kind: "campaign",
            names_the_kind: true,
            build: action_campaign,
        },
        ArnMember {
            case: "GetActionRecommendations filterArn",
            route: ACTION_RECOMMENDATIONS,
            kind: "filter",
            names_the_kind: true,
            build: action_filter,
        },
    ]
}

/// Every form of resource part that names the right resource TYPE under an owning account
/// but no resource, in `region`.
///
/// AWS writes a resource field in both the `<type>/<id>` and `<type>:<id>` forms
/// (`service_common::arn`, which reads both), so an id-less value appears in both — and in
/// the form that carries no separator at all. The issue cited only the first.
fn id_less_forms(region: &str, kind: &str) -> Vec<(String, String)> {
    vec![
        (
            "a resource part that stops after the type and a slash".to_string(),
            format!("arn:aws:personalize:{region}:{ACCOUNT}:{kind}/"),
        ),
        (
            "a resource part that stops after the type and a colon".to_string(),
            format!("arn:aws:personalize:{region}:{ACCOUNT}:{kind}:"),
        ),
        (
            "a resource part that is the bare type".to_string(),
            format!("arn:aws:personalize:{region}:{ACCOUNT}:{kind}"),
        ),
    ]
}

/// Every form of value that does not CLAIM to be a resource of `kind` because it names no
/// account that could own one, in `region`.
///
/// The account field is where an ARN says WHOSE resource it is, and the modelled `Arn`
/// `@pattern` `^arn:([a-z\d-]+):personalize:.*:.*:.+$` admits an empty one, so such a value
/// reaches the handler. The rows vary what is left beside it, because the rule is about the
/// missing account and not about any one resource name.
fn account_less_forms(region: &str, kind: &str) -> Vec<(String, String)> {
    vec![
        (
            "no account at all".to_string(),
            format!("arn:aws:personalize:{region}::{kind}/{NAME}"),
        ),
        (
            "no account and a one-character resource name".to_string(),
            format!("arn:aws:personalize:{region}::{kind}/n"),
        ),
        (
            "no account and no Region either".to_string(),
            format!("arn:aws:personalize:::{kind}/{NAME}"),
        ),
    ]
}

/// One row of the table: a request whose member under test names no resource.
struct Row {
    case: String,
    route: &'static str,
    value: String,
    body: Value,
    expected: String,
}

fn rows() -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for member in arn_members() {
        for (form, value) in id_less_forms(REGION, member.kind) {
            rows.push(Row {
                case: format!("{} given {form}", member.case),
                route: member.route,
                expected: member.expected(&value),
                body: (member.build)(&value, REGION),
                value,
            });
        }
        // A value naming no account does not claim to be a resource of the member's kind at
        // all, so EVERY operation reports it with that kind.
        for (form, value) in account_less_forms(REGION, member.kind) {
            rows.push(Row {
                case: format!("{} given {form}", member.case),
                route: member.route,
                expected: kind_qualified(member.kind, &value),
                body: (member.build)(&value, REGION),
                value,
            });
        }
    }
    rows
}

#[tokio::test]
async fn a_value_that_names_no_resource_is_refused_as_invalid_rather_than_as_absent() {    let emulator = seeded_in(REGION);

    for row in rows() {
        let refusal = emulator.refusal(row.route, row.body.clone()).await;
        assert_eq!(
            (
                refusal.status,
                refusal.code.as_str(),
                refusal.errortype.as_str()
            ),
            (400, "InvalidInputException", "InvalidInputException"),
            "case {}: expected 400 InvalidInputException in both __type and x-amzn-errortype, \
             got {refusal:?}",
            row.case
        );
        assert_eq!(
            refusal.message, row.expected,
            "case {}: expected the operation's invalid-ARN sentence naming the value the request \
             sent, got {:?}",
            row.case, refusal.message
        );
        assert_ne!(
            refusal.message,
            unresolvable(&row.value),
            "case {}: a value that can never resolve must not be reported as a resource that \
             does not exist or is not active yet, got {:?}",
            row.case,
            refusal.message
        );
    }
}

#[tokio::test]
async fn a_complete_reference_the_registry_does_not_hold_still_earns_the_existence_refusal() {
    // The complement, and what makes the message the observable that separates the two: with
    // a resource named after the type, the same member earns the refusal for a resource that
    // does not exist or is not ACTIVE yet — the path that must not regress. The Region and
    // the partition are varied because they are NOT part of the completeness rule: a
    // reference of another Region is one this registry does not hold, not an invalid one.
    let emulator = seeded_in(REGION);

    for member in arn_members() {
        for (form, name, region) in [
            ("an unregistered name", "never-created", REGION),
            ("a one-character name", "n", REGION),
            ("another commercial Region", NAME, "us-west-2"),
            ("a Region differing in one character", NAME, "us-east-2"),
            ("a Region of another partition", NAME, "cn-north-1"),
        ] {
            let value = arn(region, member.kind, name);
            let case = format!("{} given {form}", member.case);
            let refusal = emulator
                .refusal(member.route, (member.build)(&value, REGION))
                .await;
            assert_eq!(
                (refusal.status, refusal.code.as_str()),
                (400, "InvalidInputException"),
                "case {case}: expected 400 InvalidInputException, got {refusal:?}"
            );
            assert_eq!(
                refusal.message,
                unresolvable(&value),
                "case {case}: expected the existence refusal naming the request's own ARN, got \
                 {:?}",
                refusal.message
            );
            assert_ne!(
                refusal.message,
                member.expected(&value),
                "case {case}: a value naming a resource of the member's kind must not be \
                 reported as an invalid reference, got {:?}",
                refusal.message
            );
        }
    }
}

/// The Regions the rows below are driven from, so nothing in this suite is keyed to one
/// Region: each is a served Region in turn.
const REGIONS: [&str; 3] = ["us-east-1", "eu-west-1", "ap-southeast-2"];

#[tokio::test]
async fn the_refusal_is_the_same_whichever_region_serves_the_request() {
    // The rule reads the value, not the endpoint: every Region's endpoint refuses a value
    // that names no resource the same way, and resolves the references it holds — including
    // one minted for ANOTHER Region, which is a resource this registry holds like any other.
    let emulator = Emulator::new();
    seed(&emulator, REGIONS[0]);

    for served in REGIONS {
        let (status, parsed) = emulator
            .call_in(
                served,
                RECOMMENDATIONS,
                &recommendations_campaign(&arn(REGIONS[0], "campaign", NAME), REGIONS[0]),
            )
            .await;
        assert_eq!(
            status, 200,
            "case served from {served}: a registered campaign must be served whatever Region \
             the request is signed for, got {status} with {parsed}"
        );

        for member in arn_members() {
            for (form, value) in id_less_forms(served, member.kind)
                .into_iter()
                .chain(account_less_forms(served, member.kind))
            {
                let case = format!("{} given {form}, served from {served}", member.case);
                let refusal = emulator
                    .refusal_in(served, member.route, (member.build)(&value, REGIONS[0]))
                    .await;
                assert_eq!(
                    (refusal.status, refusal.code.as_str()),
                    (400, "InvalidInputException"),
                    "case {case}: expected 400 InvalidInputException, got {refusal:?}"
                );
                assert_ne!(
                    refusal.message,
                    unresolvable(&value),
                    "case {case}: a value that names no resource must not be reported as one \
                     that does not exist or is not active yet, got {:?}",
                    refusal.message
                );
            }
        }
    }
}

#[tokio::test]
async fn the_refusal_is_a_read_so_it_repeats_and_mints_nothing() {
    let emulator = seeded_in(REGION);
    let engine = &*emulator.engine;
    let value = format!("arn:aws:personalize:{REGION}:{ACCOUNT}:campaign/");
    let body = recommendations_campaign(&value, REGION);

    let before = registry::issued_recommendation_ids(engine).expect("the registry is reachable");
    let first = emulator.refusal(RECOMMENDATIONS, body.clone()).await;
    let second = emulator.refusal(RECOMMENDATIONS, body).await;
    let after = registry::issued_recommendation_ids(engine).expect("the registry is reachable");

    assert_eq!(
        (first.status, first.code.as_str(), first.message.as_str()),
        (second.status, second.code.as_str(), second.message.as_str()),
        "case repeated refusal: the same request must be refused the same way, got {first:?} \
         then {second:?}"
    );
    assert_eq!(
        before, after,
        "case repeated refusal: a refused request must mint no recommendationId, got {before:?} \
         then {after:?}"
    );
    assert!(
        registry::campaign(engine, &value).is_none(),
        "case repeated refusal: a refused request must register nothing under the value it named"
    );
}

#[tokio::test]
async fn a_registration_seam_refuses_a_value_that_names_no_resource_after_its_type() {
    // The seam side of the same rule: an entry stored under a value no read path can resolve
    // is dead on arrival and occupies the key forever, so the seam refuses it instead.
    let emulator = Emulator::new();
    let engine = &*emulator.engine;

    for kind in ["campaign", "recommender", "filter"] {
        for (form, value) in id_less_forms(REGION, kind)
            .into_iter()
            .chain(account_less_forms(REGION, kind))
        {
            let case = format!("the {kind} seam given {form} ({value:?})");
            match kind {
                "campaign" => assert!(
                    !registry::register_campaign(
                        engine,
                        Campaign::new(
                            &value,
                            NAME,
                            RecipeType::UserPersonalization,
                            items(CATALOG_SIZE)
                        )
                    ),
                    "case {case}: the seam must refuse a value that names no campaign"
                ),
                "recommender" => assert!(
                    !registry::register_recommender(
                        engine,
                        Recommender::new(&value, NAME, "Top picks for you", items(CATALOG_SIZE))
                    ),
                    "case {case}: the seam must refuse a value that names no recommender"
                ),
                _ => assert_eq!(
                    registry::register_filter(engine, &value, FILTER_EXPRESSION),
                    Ok(false),
                    "case {case}: the seam must refuse a value that names no filter"
                ),
            }
            assert!(
                registry::campaign(engine, &value).is_none()
                    && registry::recommender(engine, &value).is_none()
                    && registry::stored_filter(engine, &value).is_none(),
                "case {case}: a refused registration must store nothing"
            );
        }
    }

    // And the complement: each seam still registers a value that does name a resource.
    seed(&emulator, REGION);
}
