// SPDX-License-Identifier: CC0-1.0

//! The OVERLAY model this crate declares its local shapes from, checked against the
//! published snapshot it restates.
//!
//! RULE under test: `smithy-model/local-additions.json` restates what the snapshot declares
//! EXACTLY — the same type, the same constraint traits, the same member targets, the same
//! enum values — and differs from it only where AWS's own wire does and
//! `smithy-model/LOCAL-ADDITIONS.md` says so: one member on the hosted UI customization and
//! one value on the app client's authentication-flow type, which the snapshot declares
//! nowhere, and one member of the account-level limit that AWS reports only for a limit the
//! account has provisioned a rate for, which the snapshot marks mandatory. Those
//! restatements are what the
//! framework's validating walk enforces for the shapes declared from them, so a bound
//! dropped, mistyped or renamed here — or a member the next snapshot adds and the overlay
//! does not — would silently loosen, tighten or drop what the two app-client write
//! operations admit, with no wire test obliged to notice.
//!
//! The rows span what the rule generalises over: WHICH shape the overlay restates (two
//! operation inputs, two reported structures, an enumerated type, and the strings, integers,
//! booleans, lists and structures those target) and WHAT it restates of each (every member,
//! every member plus one local one, every member with one of them restated as the optional
//! member the wire carries, every admissible value of an enumerated type, or — for a
//! structure reached only as a nested member, whose member list codegen takes from that
//! shape's own Rust type — its type alone).
//!
//! The one thing this cannot compare is what codegen does not read: the prose documentation
//! is dropped from both sides before they are compared.
//!
//! When a refreshed snapshot declares one of the local additions itself, this suite fails and
//! the local declaration should give way to the modelled one — which is the point: the
//! overlay exists only for what the snapshot does not carry.

use serde_json::{Map, Value};

/// The published model snapshot this crate is generated from, embedded at compile time so
/// the local declarations are checked against the model rather than against a copy of it.
const SNAPSHOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice.json"
));

/// The overlay model the local declarations are generated from, embedded for the same
/// reason: what it restates of the snapshot must still match it.
const OVERLAY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

/// The shapes a local declaration adds to, each with the one member or enum value it adds:
/// the locator a rendered hosted UI customization publishes its stored style sheet at, and
/// the machine-to-machine authentication flow `GetClientToken`'s own documentation requires.
const RESTATED_WITH_LOCAL_MEMBERS: &[(&str, &str)] = &[
    (
        "com.amazonaws.cognitoidentityprovider#UICustomizationType",
        "CSSUrl",
    ),
    (
        "com.amazonaws.cognitoidentityprovider#ExplicitAuthFlowsType",
        "ALLOW_CLIENT_TOKEN_AUTH",
    ),
];

/// The shapes the overlay restates WHOLE, adding nothing: the two app-client write inputs,
/// which are declared from the overlay only so the member that targets the enumerated type
/// above resolves to the local declaration of it, and the account-level limit, whose
/// declaration is generated from the overlay. Every member the snapshot declares has to
/// be restated — one left out would stop being accepted at all — and none may be added.
const RESTATED_WHOLE: &[&str] = &[
    "com.amazonaws.cognitoidentityprovider#CreateUserPoolClientRequest",
    "com.amazonaws.cognitoidentityprovider#UpdateUserPoolClientRequest",
    "com.amazonaws.cognitoidentityprovider#LimitType",
];

/// The members the overlay restates as the OPTIONAL members AWS's wire carries, each with
/// the shape it belongs to: the provisioned rate of an account-level limit, which AWS
/// reports only for a limit the account has provisioned a rate for, while the snapshot
/// marks it `@required` with a `@default` — a declaration that leaves the state the
/// account has provisioned nothing in no rendering at all
/// (`smithy-model/LOCAL-ADDITIONS.md`). Everything else about such a member — its target
/// and every constraint trait on it — must still be the snapshot's own.
const RESTATED_AS_OPTIONAL: &[(&str, &str)] = &[(
    "com.amazonaws.cognitoidentityprovider#LimitType",
    "ProvisionedLimitValue",
)];

/// The `shapes` object of one model document.
fn model_shapes(document: &str) -> Value {
    serde_json::from_str::<Value>(document)
        .expect("the model is JSON")
        .get("shapes")
        .expect("the model carries a shapes object")
        .clone()
}

/// The traits one declaration states that codegen reads, as a map — empty where it states
/// none of them.
///
/// What is kept is the `smithy.api` namespace: the `@required`, `@default`, `@length`,
/// `@range`, `@pattern`, `@sensitive`, `@enumValue` and naming traits the validating walk and
/// the codec read. What is dropped is documentation (prose), which nothing reads from the
/// overlay.
fn read_traits(declaration: &Value) -> Map<String, Value> {
    declaration["traits"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(trait_id, _)| trait_id.starts_with("smithy.api#"))
        .filter(|(trait_id, _)| trait_id.as_str() != "smithy.api#documentation")
        .map(|(trait_id, value)| (trait_id.clone(), value.clone()))
        .collect()
}

/// The declaration of one member or one list slot, as codegen reads it: its target and the
/// traits above.
fn as_read(declaration: &Value) -> Value {
    match declaration {
        Value::Null => Value::Null,
        _ => {
            let mut read = Map::new();
            read.insert("target".to_string(), declaration["target"].clone());
            read.insert(
                "traits".to_string(),
                Value::Object(read_traits(declaration)),
            );
            Value::Object(read)
        }
    }
}

/// The traits one declaration states, `Null` where it states none but documentation.
fn traits_of(declaration: &Value) -> Value {
    match Value::Object(read_traits(declaration)) {
        Value::Object(traits) if traits.is_empty() => Value::Null,
        other => other,
    }
}

/// The local member or enum value the overlay adds to `shape_id`, or `None` for a shape it
/// adds nothing to.
fn local_member_of(shape_id: &str) -> Option<&'static str> {
    RESTATED_WITH_LOCAL_MEMBERS
        .iter()
        .find(|(shape, _)| *shape == shape_id)
        .map(|(_, member)| *member)
}

/// The member of `shape_id` the overlay restates as optional, or `None` for a shape whose
/// members are all restated as the snapshot declares them.
fn optional_member_of(shape_id: &str) -> Option<&'static str> {
    RESTATED_AS_OPTIONAL
        .iter()
        .find(|(shape, _)| *shape == shape_id)
        .map(|(_, member)| *member)
}

/// The traits `declaration` states WITHOUT the two that make a member's value mandatory on
/// the wire (`@required` and `@default`), which is what a member restated as optional has to
/// keep of the snapshot's declaration: every constraint, and no presence.
fn traits_without_presence(declaration: &Value) -> Value {
    let kept: Map<String, Value> = read_traits(declaration)
        .into_iter()
        .filter(|(trait_id, _)| {
            trait_id != "smithy.api#required" && trait_id != "smithy.api#default"
        })
        .collect();
    if kept.is_empty() {
        Value::Null
    } else {
        Value::Object(kept)
    }
}

/// The members `declared` states, as a map — empty for a shape that states none.
fn members_of(declared: &Value) -> Map<String, Value> {
    declared["members"].as_object().cloned().unwrap_or_default()
}

#[test]
fn the_overlay_restates_the_snapshot_exactly_but_for_the_documented_divergences() {
    let snapshot = model_shapes(SNAPSHOT);
    let overlay = model_shapes(OVERLAY);
    let restated = overlay
        .as_object()
        .expect("the overlay carries a shapes object");

    for (shape_id, declared) in restated {
        let case = shape_id.as_str();
        let modelled = &snapshot[case];
        assert!(
            !modelled.is_null(),
            "case {case}: the overlay restates a shape the snapshot no longer declares"
        );
        assert_eq!(
            declared["type"], modelled["type"],
            "case {case}: expected the type the snapshot gives it, got {}",
            declared["type"]
        );
        // The traits of the SHAPE are where a string's length and pattern, a number's range
        // and a list's length live, and they are the bounds the validating walk enforces for
        // every member that targets this shape — so they must be the snapshot's own.
        assert_eq!(
            traits_of(declared),
            traits_of(modelled),
            "case {case}: expected the traits the snapshot states for it, got {}",
            declared["traits"]
        );
        // A list's element is read by codegen too.
        assert_eq!(
            as_read(&declared["member"]),
            as_read(&modelled["member"]),
            "case {case}: expected the element the snapshot declares, got {}",
            declared["member"]
        );

        let modelled_members = members_of(modelled);
        let declared_members = members_of(declared);
        for (member, restated_member) in &declared_members {
            if Some(member.as_str()) == local_member_of(case) {
                continue;
            }
            let modelled_member = &modelled_members[member];
            // The one member AWS reports only in one of the limit's two states keeps the
            // snapshot's target and every constraint on it, and states no presence.
            if Some(member.as_str()) == optional_member_of(case) {
                assert_eq!(
                    restated_member["target"], modelled_member["target"],
                    "case {case}: member {member} must target the shape the snapshot targets, \
                     got {restated_member}"
                );
                assert_eq!(
                    traits_of(restated_member),
                    traits_without_presence(modelled_member),
                    "case {case}: member {member} must keep every trait the snapshot states \
                     for it but its presence, got {restated_member}"
                );
                continue;
            }
            assert_eq!(
                as_read(restated_member),
                as_read(modelled_member),
                "case {case}: member {member} must be restated as the snapshot declares it, \
                 got {restated_member}"
            );
        }
        let added: Vec<&str> = declared_members
            .keys()
            .filter(|member| !modelled_members.contains_key(*member))
            .map(String::as_str)
            .collect();
        let dropped: Vec<&String> = modelled_members
            .keys()
            .filter(|member| !declared_members.contains_key(*member))
            .collect();

        match local_member_of(case) {
            // A shape a local declaration adds to restates EVERY member the snapshot
            // declares — a member left out would be dropped from the wire, or a value left
            // out refused as unknown — and adds the one local member and no other.
            Some(local) => {
                assert!(
                    dropped.is_empty(),
                    "case {case}: every modelled member must be restated, dropped {dropped:?}"
                );
                assert_eq!(
                    added,
                    vec![local],
                    "case {case}: expected the one local member, added {added:?}"
                );
            }
            None => {
                assert!(
                    added.is_empty(),
                    "case {case}: a shape the overlay adds nothing to may add no member, \
                     added {added:?}"
                );
                // Which members a shape restated to be TARGETED has to carry depends on what
                // codegen reads of it. An enumerated type's members are its admissible
                // values, and a shape restated whole is one a declaration is generated from,
                // so both restate every member the snapshot declares. A STRUCTURE reached
                // only as a nested member declares none: codegen takes a nested shape's
                // member list from that shape's own Rust type, generated from the snapshot.
                let restates_members =
                    RESTATED_WHOLE.contains(&case) || modelled["type"] == "enum";
                if restates_members {
                    assert!(
                        dropped.is_empty(),
                        "case {case}: every modelled member must be restated, dropped \
                         {dropped:?}"
                    );
                } else if modelled["type"] == "structure" {
                    assert!(
                        declared_members.is_empty(),
                        "case {case}: a structure restated only to be targeted states its \
                         type alone, got members {:?}",
                        declared_members.keys().collect::<Vec<_>>()
                    );
                }
            }
        }
    }

    // Every shape a local declaration adds to, and every shape restated whole, is in the
    // overlay — and the snapshot still declares none of the local additions: when it does,
    // the local declaration should give way to the modelled one.
    for shape_id in RESTATED_WHOLE {
        assert!(
            restated.contains_key(*shape_id),
            "case {shape_id}: the overlay must restate the input its local declaration is \
             generated from"
        );
    }
    for (shape_id, local) in RESTATED_WITH_LOCAL_MEMBERS {
        assert!(
            restated.contains_key(*shape_id),
            "case {shape_id}: the overlay must restate the shape its local declaration is \
             generated from"
        );
        assert!(
            !members_of(&snapshot[*shape_id]).contains_key(*local),
            "case {shape_id}: the snapshot now declares {local}, so the local declaration \
             should give way to the modelled one"
        );
    }
    // And the member restated as optional is one the snapshot really does declare
    // mandatory: were the snapshot refreshed without that presence, the modelled
    // declaration would carry the wire AWS answers and the local one should give way to it.
    for (shape_id, member) in RESTATED_AS_OPTIONAL {
        assert!(
            restated.contains_key(*shape_id),
            "case {shape_id}: the overlay must restate the shape its local declaration is \
             generated from"
        );
        let modelled_member = members_of(&snapshot[*shape_id])[*member].clone();
        assert_ne!(
            traits_of(&modelled_member),
            traits_without_presence(&modelled_member),
            "case {shape_id}: the snapshot no longer makes {member} mandatory, so the local \
             declaration should give way to the modelled one"
        );
    }
}
