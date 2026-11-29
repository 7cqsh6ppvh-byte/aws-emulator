// SPDX-License-Identifier: CC0-1.0

//! The rule this suite pins: **a `$placeholder` of a filter expression may name only a
//! parameter a request could bind, so a name no `filterValues` key can carry is refused
//! where the filter is CREATED** — never stored to fail, or quietly filter nothing, at
//! inference time.
//!
//! A request binds a placeholder through the `filterValues` entry whose KEY is the
//! parameter's name ("For each placeholder parameter in your filter expression, provide
//! the parameter name (in matching case) as a key"), and that key's shape is modelled
//! `@pattern ^[A-Za-z0-9_]+$` with `@length 0..50`
//! (`smithy_query(query="shape", shape="FilterValues")`, whose key targets
//! `FilterAttributeName`), which the boundary enforces before any handler runs. A name
//! outside that set therefore names a parameter NO request can supply: an `INCLUDE`
//! expression carrying one would refuse every request naming the filter, and an
//! `EXCLUDE` one would drop its clause for every request.
//!
//! The first suite drives the rule as a table over the forms a name takes — each
//! character the expression language's bare words admit but the key shape does not, a
//! non-ASCII letter, both ends of the modelled length bound — crossed with the places an
//! expression writes a placeholder (a set's only value, a later value of a set, an
//! equality comparison, an ordering comparison, the second of two clauses) and both
//! filter kinds. The second drives the two consequences the rule removes, end to end
//! over the operations that take a `filterArn`.

use serde_json::json;

use service_com_amazonaws_personalizeruntime_amazonpersonalizeruntime::state::{
    self as registry, filter, Campaign, RecipeType,
};

use crate::support::{
    actions, ids, items, Emulator, ACTION_RECOMMENDATIONS, CHANNELS, COLUMN_GENRE, GENRES,
    RECOMMENDATIONS,
};

/// The `PERSONALIZED_ACTIONS` campaign the action rows read.
const CAMPAIGN_ACTIONS: &str = "arn:aws:personalize:us-east-1:000000000000:campaign/param-actions";
/// The `USER_PERSONALIZATION` campaign the item rows read.
const CAMPAIGN_USER: &str = "arn:aws:personalize:us-east-1:000000000000:campaign/param-user";

/// How many entries the seeded catalogs hold.
const CATALOG_SIZE: usize = 8;

/// The modelled expression a `filterValues` key — and therefore a parameter name — has to
/// match, as a refusal quotes it: without the anchor pair a whole-value pattern is written
/// with, which is how this service family quotes a `@pattern` (`src/service.rs`).
fn stated_pattern() -> String {
    filter::PARAMETER_NAME_PATTERN
        .trim_start_matches('^')
        .trim_end_matches('$')
        .to_string()
}

/// The refusal an expression naming the unbindable parameter `name` earns.
fn unbindable_message(name: &str) -> String {
    format!(
        "filter expression names the parameter ${name}, which no filterValues key can \
         carry: a parameter name must match pattern {}, and must have length less than \
         or equal to {}",
        stated_pattern(),
        filter::PARAMETER_NAME_MAX_LENGTH
    )
}

/// Every place an expression writes a `$placeholder`, as a format of the parameter name:
/// the only value of a set, a later value of a set, an equality comparison, an ordering
/// comparison, and the second clause of a two-clause expression — in both filter kinds.
fn placeholder_forms(name: &str) -> Vec<(String, String)> {
    vec![
        (
            "the only value of an Actions set".to_string(),
            format!("INCLUDE ActionID WHERE Actions.CHANNEL IN (${name})"),
        ),
        (
            "a later value of an Items set".to_string(),
            format!("EXCLUDE ItemID WHERE Items.{COLUMN_GENRE} IN (\"Comedy\", ${name})"),
        ),
        (
            "an equality comparison".to_string(),
            format!("INCLUDE ItemID WHERE Items.{COLUMN_GENRE} = ${name}"),
        ),
        (
            "an ordering comparison".to_string(),
            format!("EXCLUDE ItemID WHERE Items.YEAR >= ${name}"),
        ),
        (
            "the second of two clauses".to_string(),
            format!(
                "INCLUDE ActionID WHERE Actions.CHANNEL = \"App\" AND Actions.VALUE >= ${name}"
            ),
        ),
    ]
}

#[test]
fn the_placeholder_slot_admits_only_names_a_filter_values_key_can_carry() {
    let emulator = Emulator::new();
    let engine = &*emulator.engine;

    // Names no `filterValues` key can carry. Every one of them is spelled with
    // characters a BARE WORD of the expression language reads, so each reaches the
    // parameter slot as one word: the rows are the characters the key shape's pattern
    // refuses (`-`, `.`, `+`, `:`, a second `$`), a non-ASCII letter (the pattern admits
    // ASCII letters only), and a name one character past the modelled length bound.
    let long_name = "A".repeat(filter::PARAMETER_NAME_MAX_LENGTH + 1);
    let refused: Vec<(String, String)> = vec![
        ("a hyphen inside the name".to_string(), "MY-CHANNEL".to_string()),
        ("a trailing hyphen".to_string(), "CHANNEL-".to_string()),
        ("a hyphen alone".to_string(), "-".to_string()),
        ("a dot inside the name".to_string(), "A.B".to_string()),
        ("a plus inside the name".to_string(), "A+B".to_string()),
        ("a colon inside the name".to_string(), "A:B".to_string()),
        ("a second dollar inside the name".to_string(), "A$B".to_string()),
        ("a non-ASCII letter".to_string(), "CHÄNNEL".to_string()),
        (
            "one character past the modelled length bound".to_string(),
            long_name.clone(),
        ),
    ];

    let mut registered = 0usize;
    for (name_case, name) in &refused {
        for (form_case, expression) in placeholder_forms(name) {
            let case = format!("{name_case} in {form_case}");
            registered += 1;
            let arn =
                format!("arn:aws:personalize:us-east-1:000000000000:filter/param-{registered}");
            let outcome = registry::register_filter(engine, &arn, expression.clone());
            let message = match &outcome {
                Err(message) => message.clone(),
                Ok(_) => panic!(
                    "case {case}: {expression:?} names a parameter no filterValues key can \
                     carry and must be refused, got {outcome:?}"
                ),
            };
            let expected = unbindable_message(name);
            assert_eq!(
                message, expected,
                "case {case}: expected {expected:?}, got {message:?}"
            );
            assert!(
                registry::stored_filter(engine, &arn).is_none(),
                "case {case}: a refused expression must store no filter"
            );
        }
    }

    // Names the key shape DOES admit: the pattern's three character classes on their own
    // and together, and a name at the modelled length bound itself.
    let at_bound = "B".repeat(filter::PARAMETER_NAME_MAX_LENGTH);
    let accepted: Vec<(String, String)> = vec![
        ("uppercase letters".to_string(), "CHANNEL".to_string()),
        ("lowercase letters".to_string(), "channel".to_string()),
        ("letters and an underscore".to_string(), "MY_CHANNEL".to_string()),
        ("a leading underscore".to_string(), "_CHANNEL".to_string()),
        ("letters and digits".to_string(), "channel2".to_string()),
        ("digits alone".to_string(), "0".to_string()),
        (
            "a name at the modelled length bound".to_string(),
            at_bound.clone(),
        ),
    ];

    for (name_case, name) in &accepted {
        for (form_case, expression) in placeholder_forms(name) {
            let case = format!("{name_case} in {form_case}");
            registered += 1;
            let arn =
                format!("arn:aws:personalize:us-east-1:000000000000:filter/param-{registered}");
            assert_eq!(
                registry::register_filter(engine, &arn, expression.clone()),
                Ok(true),
                "case {case}: {expression:?} names a parameter a filterValues key can carry \
                 and must be stored"
            );
            let stored = registry::stored_filter(engine, &arn)
                .unwrap_or_else(|| panic!("case {case}: the accepted filter must be stored"));
            let referenced = stored.parsed.referenced_parameters();
            assert!(
                referenced.contains(name),
                "case {case}: expected the stored expression to reference {name:?}, got \
                 {referenced:?}"
            );
        }
    }
}

/// An emulator holding the two campaigns the end-to-end rows read.
fn seeded() -> Emulator {
    let emulator = Emulator::new();
    let engine = &*emulator.engine;
    assert!(
        registry::register_campaign(
            engine,
            Campaign::new_actions(CAMPAIGN_ACTIONS, "actions", actions(CATALOG_SIZE))
        ),
        "the campaign seam must register the PERSONALIZED_ACTIONS campaign"
    );
    assert!(
        registry::register_campaign(
            engine,
            Campaign::new(
                CAMPAIGN_USER,
                "demo",
                RecipeType::UserPersonalization,
                items(CATALOG_SIZE)
            )
        ),
        "the campaign seam must register the USER_PERSONALIZATION campaign"
    );
    emulator
}

#[tokio::test]
async fn a_name_no_request_could_bind_reaches_no_inference_call() {
    let emulator = seeded();
    let engine = &*emulator.engine;

    // One row per operation that takes a `filterArn`: the entity it recommends, the
    // clause that selects on that entity's own metadata, the value a request binds, and
    // the response members that carry the recommendations.
    let rows: [(&str, &str, &str, &str, &str, &str); 2] = [
        (
            ACTION_RECOMMENDATIONS,
            CAMPAIGN_ACTIONS,
            "ActionID",
            "Actions.CHANNEL",
            "actionList",
            "actionId",
        ),
        (
            RECOMMENDATIONS,
            CAMPAIGN_USER,
            "ItemID",
            "Items.GENRE",
            "itemList",
            "itemId",
        ),
    ];

    for (index, (route, campaign, subject, clause, list_member, id_member)) in
        rows.into_iter().enumerate()
    {
        // The value the bound parameter selects on, written the way a `filterValues`
        // entry writes a string value.
        let selected = if route == ACTION_RECOMMENDATIONS {
            CHANNELS[0]
        } else {
            GENRES[0]
        };
        let bound = format!("\"{selected}\"");

        // A name the key shape admits: the filter works, which is what makes the
        // refusal of the other names a statement about the NAME and not about filters.
        let usable = format!("arn:aws:personalize:us-east-1:000000000000:filter/usable-{index}");
        let expression = format!("INCLUDE {subject} WHERE {clause} IN ($SELECTED)");
        assert_eq!(
            registry::register_filter(engine, &usable, expression.clone()),
            Ok(true),
            "case {route}: {expression:?} must be stored"
        );
        let response = emulator
            .ok(
                route,
                json!({
                    "campaignArn": campaign,
                    "userId": "user-1",
                    "filterArn": usable,
                    "filterValues": { "SELECTED": bound },
                }),
            )
            .await;
        let returned = ids(&response, list_member, id_member);
        assert!(
            !returned.is_empty(),
            "case {route}: a bound INCLUDE filter keeps some of the catalog, got {returned:?}"
        );

        // The same expression with a name no key can carry, in both kinds: neither is
        // stored, so neither can refuse a request that cannot be satisfied (INCLUDE) nor
        // serve one whose clause was silently dropped (EXCLUDE). What the request naming
        // it gets is the data plane's answer for a `filterArn` that resolves to nothing.
        for kind in ["INCLUDE", "EXCLUDE"] {
            let arn = format!(
                "arn:aws:personalize:us-east-1:000000000000:filter/unbindable-{kind}-{index}"
            );
            let expression = format!("{kind} {subject} WHERE {clause} IN ($SELECTED-VALUE)");
            let outcome = registry::register_filter(engine, &arn, expression.clone());
            assert_eq!(
                outcome,
                Err(unbindable_message("SELECTED-VALUE")),
                "case {route} {kind}: {expression:?} must be refused where the filter is \
                 created, got {outcome:?}"
            );

            let refusal = emulator
                .refusal(
                    route,
                    json!({
                        "campaignArn": campaign,
                        "userId": "user-1",
                        "filterArn": arn,
                        "filterValues": { "SELECTED": bound },
                    }),
                )
                .await;
            let expected = format!("{arn} does not exist or is not active yet.");
            assert_eq!(
                (refusal.status, refusal.code.as_str()),
                (400, "InvalidInputException"),
                "case {route} {kind}: expected 400 InvalidInputException, got {refusal:?}"
            );
            assert_eq!(
                refusal.message, expected,
                "case {route} {kind}: expected {expected:?}, got {:?}",
                refusal.message
            );
        }
    }
}
