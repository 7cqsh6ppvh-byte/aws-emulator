// SPDX-License-Identifier: CC0-1.0

//! The one rule every inference operation applies to the personalization input its
//! resolved resource needs, driven through all three of them.
//!
//! The rule: the resolved resource states which personalization input it needs
//! (`RequiredInput`, from the recipe type a campaign deploys or the use case a
//! recommender is backed by), and a request that does not supply THAT member — read
//! through this crate's one presence rule, so an empty string is a member not supplied —
//! is refused with `InvalidInputException` (HTTP 400) naming the member, while a request
//! that omits the input the resource does NOT need is served.
//!
//! The three handlers decide it with one registry predicate
//! (`RequiredInput::missing_input`), so the rows span an operation from each of them,
//! every `RequiredInput` answer (`userId`, `itemId`, neither), both resource kinds
//! (campaign and recommender) and both forms an absent member arrives in.

use serde_json::{json, Map, Value};

use service_com_amazonaws_personalizeruntime_amazonpersonalizeruntime::state::{
    self as registry, Campaign, RecipeType, Recommender,
};

use crate::support::{
    actions, items, Emulator, ACTION_RECOMMENDATIONS, PERSONALIZE_RANKING, RECOMMENDATIONS,
};

/// How many entries each seeded catalog holds.
const CATALOG_SIZE: usize = 6;

/// The `userId` a row supplies.
const USER: &str = "user-1";
/// The `itemId` a row supplies: an entry the seeded catalogs hold.
const ITEM: &str = "item-1";

/// Which request member each recipe type's campaign requires.
///
/// Hand-written. Sources: the `GetRecommendations` doc for the two recipe types it
/// serves ("USER_PERSONALIZATION - userId required, itemId not used RELATED_ITEMS -
/// itemId required, userId not used"), the `GetPersonalizedRanking` doc for
/// `PERSONALIZED_RANKING` (`userId` is `@required`: "The user for which you want the
/// campaign to provide a personalized ranking") and the `GetActionRecommendations` doc
/// for `PERSONALIZED_ACTIONS` ("The user ID of the user to provide action
/// recommendations for",
/// `smithy_query(query="doc",shape="GetActionRecommendationsRequest",member="userId")`).
const RECIPE_TYPE_MEMBERS: [(RecipeType, Option<&str>); 4] = [
    (RecipeType::UserPersonalization, Some("userId")),
    (RecipeType::RelatedItems, Some("itemId")),
    (RecipeType::PersonalizedRanking, Some("userId")),
    (RecipeType::PersonalizedActions, Some("userId")),
];

/// Which request member a domain recommender's use case requires, for the use cases the
/// rows below name. Hand-written; source: the registry's `RECOMMENDER_USE_CASES`
/// catalog, which records the "Choosing recommender use cases" page the
/// `GetRecommendations` doc points at. One entry of each answer, none of them the entry
/// a row's campaign covers.
const USE_CASE_MEMBERS: [(&str, Option<&str>); 3] = [
    ("Recommended for you", Some("userId")),
    ("Frequently bought together", Some("itemId")),
    ("Most viewed", None),
];

/// The campaign ARN a recipe type's seeded campaign is keyed by.
fn campaign_arn(recipe_type: RecipeType) -> String {
    format!(
        "arn:aws:personalize:us-east-1:000000000000:campaign/{}",
        recipe_type.as_str().to_lowercase()
    )
}

/// The recommender ARN a use case's seeded recommender is keyed by.
fn recommender_arn(use_case: &str) -> String {
    format!(
        "arn:aws:personalize:us-east-1:000000000000:recommender/{}",
        use_case.to_lowercase().replace(' ', "-")
    )
}

/// An emulator holding one registered campaign per recipe type and one registered
/// recommender per use case the rows name.
fn seeded() -> Emulator {
    let emulator = Emulator::new();
    let engine = &*emulator.engine;
    for (recipe_type, _) in RECIPE_TYPE_MEMBERS {
        let arn = campaign_arn(recipe_type);
        let campaign = match recipe_type {
            RecipeType::PersonalizedActions => {
                Campaign::new_actions(&arn, "demo", actions(CATALOG_SIZE))
            }
            _ => Campaign::new(&arn, "demo", recipe_type, items(CATALOG_SIZE)),
        };
        assert!(
            registry::register_campaign(engine, campaign),
            "case {arn}: the campaign seam must register the campaign"
        );
    }
    for (use_case, _) in USE_CASE_MEMBERS {
        let arn = recommender_arn(use_case);
        assert!(
            registry::register_recommender(
                engine,
                Recommender::new(&arn, "demo", use_case, items(CATALOG_SIZE))
            ),
            "case {arn}: the recommender seam must register the recommender"
        );
    }
    emulator
}

/// The forms an absent personalization member arrives in, both of which every handler
/// reads as "not supplied": left out of the body, or sent as the empty string (these
/// members are modelled `@length` from 0, so the request boundary admits an empty string
/// and the handler is what reads it as naming no user and no item).
#[derive(Clone, Copy, Debug)]
enum Absent {
    LeftOut,
    Empty,
}

impl Absent {
    /// How the form reads in an assertion message.
    fn label(self) -> &'static str {
        match self {
            Self::LeftOut => "left out",
            Self::Empty => "sent empty",
        }
    }
}

/// `base` with `member` absent in the form `absent`.
fn without(base: &Value, member: &str, absent: Absent) -> Value {
    let mut object: Map<String, Value> = base
        .as_object()
        .expect("a request body is a JSON object")
        .clone();
    match absent {
        Absent::Empty => {
            object.insert(member.to_string(), Value::from(""));
        }
        Absent::LeftOut => {
            object.remove(member);
        }
    }
    Value::Object(object)
}

/// One row: an operation, the resource it resolves, and the member that resource needs.
struct Row {
    /// How the row reads in an assertion message.
    case: String,
    /// The operation's modelled route.
    route: &'static str,
    /// The request with every member the operation models supplied — the positive
    /// control.
    body: Value,
    /// The personalization members this operation models, which the row varies.
    members: &'static [&'static str],
    /// The member the resolved resource requires, or `None` when it requires neither.
    required: Option<&'static str>,
    /// The forms this row's `userId` can be absent in: a member the model marks
    /// `@required` can only arrive empty, because leaving it out is the request
    /// boundary's own refusal and not this rule's.
    user_id_forms: &'static [Absent],
    /// The output list member a served response reports its entries in.
    list_member: &'static str,
}

/// Every row: one per (operation, resolved resource) pair the rule covers.
fn rows() -> Vec<Row> {
    let mut rows = Vec::new();
    for (recipe_type, required) in RECIPE_TYPE_MEMBERS {
        let arn = campaign_arn(recipe_type);
        let case = format!(
            "{} through {}",
            recipe_type.as_str(),
            recipe_type.operation()
        );
        rows.push(match recipe_type {
            RecipeType::PersonalizedActions => Row {
                case,
                route: ACTION_RECOMMENDATIONS,
                body: json!({ "campaignArn": arn, "userId": USER }),
                members: &["userId"],
                required,
                user_id_forms: &[Absent::LeftOut, Absent::Empty],
                list_member: "actionList",
            },
            RecipeType::PersonalizedRanking => Row {
                case,
                route: PERSONALIZE_RANKING,
                body: json!({
                    "campaignArn": arn,
                    "userId": USER,
                    "inputList": [ITEM, "item-2"],
                }),
                members: &["userId"],
                required,
                // `GetPersonalizedRanking$userId` is `@required`.
                user_id_forms: &[Absent::Empty],
                list_member: "personalizedRanking",
            },
            _ => Row {
                case,
                route: RECOMMENDATIONS,
                body: json!({ "campaignArn": arn, "userId": USER, "itemId": ITEM }),
                members: &["userId", "itemId"],
                required,
                user_id_forms: &[Absent::LeftOut, Absent::Empty],
                list_member: "itemList",
            },
        });
    }
    for (use_case, required) in USE_CASE_MEMBERS {
        let arn = recommender_arn(use_case);
        rows.push(Row {
            case: format!("the {use_case:?} recommender through GetRecommendations"),
            route: RECOMMENDATIONS,
            body: json!({ "recommenderArn": arn, "userId": USER, "itemId": ITEM }),
            members: &["userId", "itemId"],
            required,
            user_id_forms: &[Absent::LeftOut, Absent::Empty],
            list_member: "itemList",
        });
    }
    rows
}

/// The forms `member` can be absent in on this row.
fn forms(row: &Row, member: &str) -> &'static [Absent] {
    if member == "userId" {
        row.user_id_forms
    } else {
        &[Absent::LeftOut, Absent::Empty]
    }
}

/// Assert the request `body` is SERVED: the input the resolved resource needs is
/// supplied, so nothing is left for this rule to refuse.
async fn assert_served(emulator: &Emulator, row: &Row, case: &str, body: Value) {
    let (status, parsed) = emulator.call(row.route, &body).await;
    let entries = parsed
        .get(row.list_member)
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or_default();
    assert_eq!(
        (status, entries > 0),
        (200, true),
        "case {case}: expected a served response reporting {}, got {status} with {parsed}",
        row.list_member
    );
}

/// Assert the request `body` is refused for the member `member` the resolved resource
/// requires: 400 `InvalidInputException`, worded by the operation but opening with that
/// member's name.
async fn assert_refused(emulator: &Emulator, row: &Row, case: &str, body: Value, member: &str) {
    let refusal = emulator.refusal(row.route, body).await;
    assert_eq!(
        (
            refusal.status,
            refusal.code.as_str(),
            refusal.errortype.as_str()
        ),
        (400, "InvalidInputException", "InvalidInputException"),
        "case {case}: expected 400 InvalidInputException, got {refusal:?}"
    );
    let opening = format!("{member} is required");
    assert!(
        refusal.message.starts_with(&opening),
        "case {case}: expected a refusal opening with {opening:?}, got {:?}",
        refusal.message
    );
}

#[tokio::test]
async fn only_the_input_the_resolved_resource_requires_is_refused_when_absent() {
    let emulator = seeded();

    for row in rows() {
        // The positive control: every member supplied, so the request is served.
        let case = format!("{}: every member supplied", row.case);
        assert_served(&emulator, &row, &case, row.body.clone()).await;

        // One member absent at a time: the resource's required member earns the refusal
        // naming it, and the member the resource does not use changes nothing.
        for member in row.members {
            for absent in forms(&row, member) {
                let case = format!("{}: {member} {}", row.case, absent.label());
                let body = without(&row.body, member, *absent);
                match row.required {
                    Some(required) if required == *member => {
                        assert_refused(&emulator, &row, &case, body, required).await;
                    }
                    _ => assert_served(&emulator, &row, &case, body).await,
                }
            }
        }

        // Every personalization member absent at once: still exactly the one refusal
        // the resolved resource's required input decides, and still served when it
        // requires neither.
        let case = format!("{}: no personalization input at all", row.case);
        let mut body = row.body.clone();
        for member in row.members {
            body = without(&body, member, Absent::Empty);
        }
        match row.required {
            Some(required) => assert_refused(&emulator, &row, &case, body, required).await,
            None => assert_served(&emulator, &row, &case, body).await,
        }
    }
}

#[tokio::test]
async fn the_registry_requires_the_member_each_recipe_type_and_use_case_documents() {
    // The rule's one fact, read straight off the registry: every recipe type and every
    // use case answers the member the tables above record — including the recipe type
    // whose serving operation takes its required input from the request alone, which no
    // handler used to ask about.
    for (recipe_type, member) in RECIPE_TYPE_MEMBERS {
        let answered = recipe_type.required_input().member();
        assert_eq!(
            answered,
            member,
            "case {}: expected the required member {member:?}, got {answered:?}",
            recipe_type.as_str()
        );
    }
    for (use_case, member) in USE_CASE_MEMBERS {
        let answered = registry::use_case_required_input(use_case)
            .unwrap_or_else(|| panic!("case {use_case:?}: the use case must be a known one"))
            .member();
        assert_eq!(
            answered, member,
            "case {use_case:?}: expected the required member {member:?}, got {answered:?}"
        );
    }
}
