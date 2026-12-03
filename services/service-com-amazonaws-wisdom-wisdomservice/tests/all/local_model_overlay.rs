// SPDX-License-Identifier: CC0-1.0

//! The local model overlay, checked against the published model snapshot it stands beside.
//!
//! `smithy-model/com-amazonaws-wisdom-wisdomservice.json` is kept EXACTLY as shipped, and
//! the shapes whose wire contract AWS does not spell the way that snapshot does are
//! generated from the small overlay `smithy-model/local-additions.json` instead (see
//! `smithy-model/LOCAL-ADDITIONS.md`). The overlay therefore RESTATES a good deal of the
//! snapshot, and anything it restates must still BE what the snapshot says — otherwise a
//! type on the wire would be narrower or wider than the model without any other test
//! noticing.
//!
//! This suite is that check, and it is also the one place the deliberate differences are
//! enumerated: every shape the overlay declares is compared declaration for declaration
//! with the snapshot's, except for the members each row of [`ADDED_MEMBERS`] adds, the
//! shapes restated for their type alone ([`MEMBERLESS_SHAPES`]), the shapes the snapshot
//! does not declare at all ([`ADDED_SHAPES`]) and the ones whose declaration differs on
//! purpose ([`WIDER_SHAPES`]). A refreshed snapshot that declares one of the added members
//! itself, or that changes a target, value set, constraint or timestamp format the overlay
//! restates, fails here rather than silently changing what the service reports — and the
//! local declaration should then give way to the modelled one.
//!
//! What each difference IS on the wire is asserted by the suites that drive it:
//! `quick_response_optional_members` for `attributeList`, `knowledge_base_last_modified`
//! for the two knowledge-base members, and `content_api_refusals` for the media types
//! `StartContentUpload` accepts and quotes back.

use serde_json::{Map, Value};

/// The published model snapshot this crate is generated from, embedded at compile time so
/// the overlay is checked against the model rather than against a copy of it.
const SNAPSHOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-wisdom-wisdomservice.json"
));

/// The overlay model the local declarations are generated from, embedded for the same
/// reason: what it restates of the snapshot must still match it.
const OVERLAY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

/// Each shape the overlay restates WITH members the snapshot does not declare, and exactly
/// which members those are: the ones AWS answers with and the snapshot predates.
const ADDED_MEMBERS: [(&str, &[&str]); 3] = [
    ("com.amazonaws.wisdom#QuickResponseData", &["attributeList"]),
    (
        "com.amazonaws.wisdom#KnowledgeBaseData",
        &["lastModifiedTime", "lastModifiedRegion"],
    ),
    (
        "com.amazonaws.wisdom#KnowledgeBaseSummary",
        &["lastModifiedTime", "lastModifiedRegion"],
    ),
];

/// The shapes the overlay restates for their TYPE alone: codegen resolves a structure or
/// union member through the Rust field's type (the modelled type in `shared_types`),
/// reading only the shape's type from the model.
const MEMBERLESS_SHAPES: [&str; 5] = [
    "com.amazonaws.wisdom#QuickResponseContents",
    "com.amazonaws.wisdom#GroupingConfiguration",
    "com.amazonaws.wisdom#SourceConfiguration",
    "com.amazonaws.wisdom#RenderingConfiguration",
    "com.amazonaws.wisdom#ServerSideEncryptionConfiguration",
];

/// The shapes the overlay declares that the snapshot does not declare AT ALL, each with
/// what it is for.
const ADDED_SHAPES: [(&str, &str); 1] = [(
    // The target of `lastModifiedRegion`, as the CURRENT model of this same endpoint
    // declares it (`com.amazonaws.qconnect#AwsRegion`): a Region label, 8..31 characters.
    "com.amazonaws.wisdom#AwsRegion",
    "the target of the lastModifiedRegion members above",
)];

/// The shapes whose overlay declaration differs from the snapshot's on purpose, because
/// the live service's own is wider, each with the member it is reached through.
const WIDER_SHAPES: [(&str, &str); 1] = [(
    // The media types the live service admits for `StartContentUpload$contentType`: the
    // recorded refusal of a media type outside the set quotes a pattern whose FIRST
    // alternative is `(application/json\+guide)`, which the snapshot's does not carry.
    "com.amazonaws.wisdom#ContentType",
    "StartContentUpload$contentType",
)];

/// The operation shapes the overlay restates: codegen reads an input shape's route off the
/// operation that takes it (`@http`), so a request shape in the overlay needs its operation
/// there too.
const RESTATED_OPERATIONS: [&str; 1] = ["com.amazonaws.wisdom#StartContentUpload"];

#[test]
fn the_overlay_restates_the_snapshot_exactly_but_for_what_it_deliberately_adds() {
    let snapshot = model_shapes(SNAPSHOT);
    let overlay = model_shapes(OVERLAY);
    let restated = overlay
        .as_object()
        .expect("the overlay carries a shapes object");

    for (shape_id, declared) in restated {
        if let Some((_, purpose)) = ADDED_SHAPES
            .iter()
            .find(|(added, _)| added == &shape_id.as_str())
        {
            // A shape the snapshot does not declare: it is the overlay's own, so there is
            // nothing to compare it with — only that the snapshot has not grown one of
            // that name since, which would make the local declaration contend with it.
            assert!(
                snapshot[shape_id].is_null(),
                "case {shape_id:?}: the snapshot now declares this shape, so the local one \
                 ({purpose}) should give way to it"
            );
            continue;
        }

        let modelled = &snapshot[shape_id];
        assert!(
            !modelled.is_null(),
            "case {shape_id:?}: the overlay declares a shape the snapshot does not, and it \
             is not listed as one of the overlay's own"
        );

        if let Some((_, member)) = WIDER_SHAPES
            .iter()
            .find(|(wider, _)| wider == &shape_id.as_str())
        {
            // Declared wider than the snapshot ON PURPOSE: what it admits is asserted on
            // the wire by the suite that drives `member`, so all this row pins is that the
            // two really do differ — a snapshot refreshed to the live declaration should
            // retire the local one.
            assert_ne!(
                without_docs(declared),
                without_docs(modelled),
                "case {shape_id:?}: the snapshot now declares what the live service does \
                 for {member}, so the local declaration should give way to it"
            );
            continue;
        }

        if MEMBERLESS_SHAPES.contains(&shape_id.as_str()) {
            // Restated for its type alone (see the constant): the modelled Rust type
            // carries the members.
            assert_eq!(
                declared["type"], modelled["type"],
                "case {shape_id:?}: must be restated with the type the snapshot gives it"
            );
            assert!(
                declared["members"].as_object().is_some_and(Map::is_empty),
                "case {shape_id:?}: restated for its type alone, so it must declare no \
                 members"
            );
            continue;
        }

        if let Some((_, added)) = ADDED_MEMBERS
            .iter()
            .find(|(with_additions, _)| with_additions == &shape_id.as_str())
        {
            // The snapshot's members, restated as the snapshot declares them, plus the
            // ones AWS carries and it does not — which is what the whole declaration must
            // come to once the added members are taken back out again.
            let modelled_members = modelled["members"]
                .as_object()
                .unwrap_or_else(|| panic!("case {shape_id:?}: the snapshot declares members"));
            for member in *added {
                assert!(
                    !modelled_members.contains_key(*member),
                    "case {shape_id:?}: the snapshot now declares {member}, so the local \
                     declaration should give way to the modelled member"
                );
            }
            let mut reduced = declared.clone();
            let declared_members = reduced["members"]
                .as_object_mut()
                .unwrap_or_else(|| panic!("case {shape_id:?}: the overlay declares members"));
            for member in *added {
                assert!(
                    declared_members.remove(*member).is_some(),
                    "case {shape_id:?}: the overlay must declare the member {member} it is \
                     listed as adding"
                );
            }
            assert_eq!(
                without_docs(&reduced),
                without_docs(modelled),
                "case {shape_id:?}: apart from {added:?} it must be restated exactly as the \
                 snapshot declares it"
            );
            continue;
        }

        if RESTATED_OPERATIONS.contains(&shape_id.as_str()) {
            assert_eq!(
                without_docs(declared),
                without_docs(modelled),
                "case {shape_id:?}: an operation is restated only so the input shape finds \
                 its route, so it must be restated exactly as the snapshot declares it"
            );
            continue;
        }

        assert_eq!(
            without_docs(declared),
            without_docs(modelled),
            "case {shape_id:?}: must be restated exactly as the snapshot declares it"
        );
    }

    // And every shape the rows above name is really IN the overlay, so a row cannot go on
    // excusing a difference the overlay no longer has.
    for shape_id in ADDED_MEMBERS
        .iter()
        .map(|(shape, _)| *shape)
        .chain(MEMBERLESS_SHAPES)
        .chain(ADDED_SHAPES.iter().map(|(shape, _)| *shape))
        .chain(WIDER_SHAPES.iter().map(|(shape, _)| *shape))
        .chain(RESTATED_OPERATIONS)
    {
        assert!(
            restated.contains_key(shape_id),
            "case {shape_id:?}: listed as a shape the overlay declares, but it declares none"
        );
    }
}

/// The `shapes` object of one model document.
fn model_shapes(model: &str) -> Value {
    let parsed: Value = serde_json::from_str(model).expect("a model document must be JSON");
    let shapes = parsed["shapes"]
        .as_object()
        .expect("a model document must carry a shapes object")
        .clone();
    Value::Object(shapes)
}

/// `declaration` with every documentation trait dropped, recursively — and with a traits
/// object left empty by that dropped too, so a member the snapshot documents and nothing
/// else compares equal to the same member restated with no traits at all.
///
/// Documentation is prose: the overlay restates what codegen READS — targets, types, enum
/// values, constraint traits and the timestamp format — so comparing declarations has to
/// ignore the traits that carry no behaviour.
fn without_docs(declaration: &Value) -> Value {
    const PROSE: [&str; 2] = ["smithy.api#documentation", "smithy.api#examples"];
    match declaration {
        Value::Object(members) => Value::Object(
            members
                .iter()
                .filter(|(key, _)| !PROSE.contains(&key.as_str()))
                .map(|(key, value)| (key.clone(), without_docs(value)))
                .filter(|(key, value)| {
                    key.as_str() != "traits" || !value.as_object().is_some_and(Map::is_empty)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(without_docs).collect()),
        other => other.clone(),
    }
}
