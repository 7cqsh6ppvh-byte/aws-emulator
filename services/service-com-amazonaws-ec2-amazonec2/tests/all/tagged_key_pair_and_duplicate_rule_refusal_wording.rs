// SPDX-License-Identifier: CC0-1.0

//! The WORDING of two EC2 refusals, driven over the wire the service actually speaks —
//! `ec2Query`, through the crate's shared [`super::ec2_query`] harness.
//!
//! The rule under test: an error message is part of the contract, so a refusal carries the
//! sentence AWS words for its error CLASS — the fixed text exactly as AWS writes it, with only
//! the parts AWS interpolates taken from the request and from the store. Two families:
//!
//! * A TAGGING call told a resource id the account holds no resource for names the resource's
//!   KIND the way the model spells that resource type — the `key-pair` member of the modelled
//!   `ResourceType` enum — in the `The <kind> ID '<id>' does not exist` sentence every other
//!   taggable resource of this service answers with, and not in English words.
//! * A Traffic Mirror filter rule create or modify that would take a rule number one direction
//!   of the filter already holds says that the NUMBER is taken — `Rule number <n> is already in
//!   use` — rather than borrowing another numbered-rule family's "identified by … already
//!   exists." template.
//!
//! The rows differ along what each rule generalises over: which operation of the tag plane
//! answers, which form the key-pair id takes, whether the account holds another key pair
//! beside the one named, which rule number collides, which direction holds it, and whether the
//! collision is reached by a create or by a modify. The sentences are spelled out here as
//! literals rather than read from `ec2::state`: a suite that imported the service's own
//! constant would pass by agreeing with itself.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code, error_message, tag_report, tagging};
use super::wire::{child, child_text, document, param, Param};

/// The Region every call here is signed for. Nothing in these refusals is Region-scoped; the
/// Region only selects the ec2Query envelope.
const REGION: &str = "us-west-2";

/// EC2's code for a key pair a request named that the account holds none of (AWS's
/// `InvalidKeyPair.NotFound` error-code entry).
const INVALID_KEY_PAIR_NOT_FOUND: &str = "InvalidKeyPair.NotFound";

/// EC2's code for a rule number one direction of one Traffic Mirror filter already holds a rule
/// at (EC2 API "Error codes": `TrafficMirrorFilterRuleAlreadyExists`).
const TRAFFIC_MIRROR_FILTER_RULE_ALREADY_EXISTS: &str = "TrafficMirrorFilterRuleAlreadyExists";

/// The directions a Traffic Mirror rule filters in, as the modelled `TrafficDirection` enum
/// declares them (`smithy_query(query="shape",shape="TrafficDirection")` is `egress | ingress`),
/// so every row below is asserted on each of the filter's two numbered rule sets.
const TRAFFIC_DIRECTIONS: &[&str] = ec2::ops::types::TRAFFIC_DIRECTION_VALUES;

/// The destination block every rule here matches.
const DESTINATION_CIDR: &str = "10.2.0.0/16";

/// The source block every rule here matches.
const SOURCE_CIDR: &str = "10.1.0.0/16";

fn emulator() -> MultiServiceRouter {
    super::ec2_query::emulator().0
}

/// One `action` call carrying `params`, as its HTTP status and XML body.
async fn invoke(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// One `action` call that has to succeed, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = invoke(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// The refusal `action` answers for `params`, asserted to be HTTP 400 `code` carrying exactly
/// `message`.
async fn assert_refusal(
    case: &str,
    router: &MultiServiceRouter,
    action: &str,
    params: &[Param],
    code: &str,
    message: &str,
) {
    let (status, body) = invoke(router, action, params).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400 from {action}, got {status} with body {body}"
    );
    let answered_code = error_code(&body);
    assert_eq!(
        answered_code, code,
        "case {case:?}: expected the code {code:?} from {action}, got {answered_code:?} in {body}"
    );
    let answered = error_message(&body);
    assert_eq!(
        answered, message,
        "case {case:?}: expected the message {message:?} from {action}, got {answered:?}"
    );
}

// ---------------------------------------------------------------------------
// Family 1: a tagging call told a key-pair id the account holds no key pair for
// ---------------------------------------------------------------------------

/// Key-pair ids no key pair of the account is stored under, in both forms EC2 has issued
/// resource ids in: `key-` with 8 lowercase hexadecimal digits, or with 17 under a leading `0`
/// — the forms the crate reads an id of a kind EC2 could have ISSUED by, the ones the model's
/// own id patterns spell (`^vpc-([0-9a-f]{8}|[0-9a-f]{17})$`; `KeyPairId` itself is a plain
/// `String`, `smithy_query(query="shape",shape="KeyPairId")`). A value outside them is no id of
/// this kind at all, which is a different refusal and another suite's subject.
const ABSENT_KEY_PAIR_IDS: &[&str] = &[
    "key-0000000000000008d",
    "key-0123456789abcdef0",
    "key-0fedcba987654321f",
    "key-00000001",
    "key-abcdef12",
];

/// The sentence a tagging call answers for a key-pair id that names no key pair, as AWS words
/// the class: the fixed `The key-pair ID '` and `' does not exist` around the id the REQUEST
/// carried.
fn absent_key_pair_message(key_pair_id: &str) -> String {
    format!("The key-pair ID '{key_pair_id}' does not exist")
}

/// Both halves of the tag plane are told an id without being told its kind, so both reach the
/// one resolver: whichever of them refuses a key-pair id the account holds no key pair for
/// carries that refusal's own sentence, with the kind spelled as the model spells that resource
/// type.
///
/// `CreateTags` is held to the WHOLE refusal, status and code included: a tag write naming a
/// resource EC2 cannot resolve writes nothing and is refused. `DeleteTags` is held to the
/// SENTENCE alone — whether a delete of the tags of an absent resource is refused at all, or
/// served, is a different question from how a refusal of it is worded, and this suite is about
/// the wording; so a served `DeleteTags` passes here while a refused one has to carry exactly
/// this code and this sentence.
async fn assert_absent_key_pair_wording(
    case: &str,
    router: &MultiServiceRouter,
    action: &str,
    key_pair_id: &str,
) {
    let params = tagging(key_pair_id, &[("Name", "absent")]);
    let message = absent_key_pair_message(key_pair_id);
    if action == "CreateTags" {
        assert_refusal(
            case,
            router,
            action,
            &params,
            INVALID_KEY_PAIR_NOT_FOUND,
            &message,
        )
        .await;
        return;
    }
    let (status, body) = invoke(router, action, &params).await;
    if status == 200 {
        return;
    }
    assert_eq!(
        status, 400,
        "case {case:?}: {action} must either serve the call or refuse it 400, got {status} with \
         body {body}"
    );
    let answered_code = error_code(&body);
    assert_eq!(
        answered_code, INVALID_KEY_PAIR_NOT_FOUND,
        "case {case:?}: expected the code {INVALID_KEY_PAIR_NOT_FOUND:?} from {action}, got \
         {answered_code:?} in {body}"
    );
    let answered = error_message(&body);
    assert_eq!(
        answered, message,
        "case {case:?}: expected the message {message:?} from {action}, got {answered:?}"
    );
}

/// Both halves of the tag plane word an absent key-pair id the one way, over both forms EC2 has
/// issued resource ids in.
#[tokio::test]
async fn both_tagging_calls_word_an_absent_key_pair_id_with_the_modelled_resource_type() {
    for action in ["CreateTags", "DeleteTags"] {
        for key_pair_id in ABSENT_KEY_PAIR_IDS {
            let router = emulator();
            let case = format!("{action} naming {key_pair_id} in an empty account");
            assert_absent_key_pair_wording(&case, &router, action, key_pair_id).await;
        }
    }
}

/// The same refusal names the id the REQUEST carried and not one the store holds: an account
/// that already holds a key pair — whose own id a tagging call accepts — still refuses another
/// id with that id in the sentence.
#[tokio::test]
async fn an_absent_key_pair_id_is_named_from_the_request_beside_a_stored_key_pair() {
    let router = emulator();
    let created = ok(
        "the seeded key pair",
        &router,
        "CreateKeyPair",
        &[param("KeyName", "seeded-pair")],
    )
    .await;
    let stored_id = element(&created, "keyPairId").unwrap_or_else(|| {
        panic!("the create must report the key pair's id: {created}")
    });

    // The key pair the account DOES hold is taggable through the same resolver, so the refusals
    // below are about resolving the id and not about the kind being untaggable.
    ok(
        "tagging the stored key pair",
        &router,
        "CreateTags",
        &tagging(&stored_id, &[("Name", "stored")]),
    )
    .await;
    let reported = tag_report(&router, REGION, "tagging the stored key pair", &stored_id).await;
    assert!(
        reported
            .iter()
            .any(|(_, _, key, value)| key == "Name" && value == "stored"),
        "case {stored_id:?}: the stored key pair must carry the tag it was given, got {reported:?}"
    );

    for action in ["CreateTags", "DeleteTags"] {
        for key_pair_id in ABSENT_KEY_PAIR_IDS {
            if *key_pair_id == stored_id {
                continue;
            }
            let case = format!("{action} naming {key_pair_id} beside the stored {stored_id}");
            assert_absent_key_pair_wording(&case, &router, action, key_pair_id).await;
        }
    }
}

// ---------------------------------------------------------------------------
// Family 2: a Traffic Mirror filter rule number one direction already holds
// ---------------------------------------------------------------------------

/// The rule numbers each row collides on: the floor of the numbered set, the number the recorded
/// unit used, and larger ones, so the sentence is asserted over values of several magnitudes
/// rather than one. The model puts no `@range` on `RuleNumber`
/// (`smithy_query(query="operation",operation="CreateTrafficMirrorFilterRule")`).
const COLLIDING_RULE_NUMBERS: &[i32] = &[1, 100, 1_000, 32_766];

/// The sentence a Traffic Mirror filter rule create or modify answers for a rule number the
/// direction already holds, as AWS words the class: the fixed `Rule number ` and ` is already in
/// use` around the number the REQUEST carried.
fn rule_number_in_use_message(rule_number: i32) -> String {
    format!("Rule number {rule_number} is already in use")
}

/// The form fields of one `CreateTrafficMirrorFilterRule` request.
fn rule_params(
    filter_id: &str,
    traffic_direction: &str,
    rule_number: i32,
    rule_action: &str,
) -> Vec<Param> {
    vec![
        param("TrafficMirrorFilterId", filter_id),
        param("TrafficDirection", traffic_direction),
        param("RuleNumber", &rule_number.to_string()),
        param("RuleAction", rule_action),
        param("DestinationCidrBlock", DESTINATION_CIDR),
        param("SourceCidrBlock", SOURCE_CIDR),
    ]
}

/// One Traffic Mirror filter, and the id it was minted with.
async fn created_filter(case: &str, router: &MultiServiceRouter) -> String {
    let body = ok(case, router, "CreateTrafficMirrorFilter", &[]).await;
    element(&body, "trafficMirrorFilterId")
        .unwrap_or_else(|| panic!("case {case:?}: the create must report the filter's id: {body}"))
}

/// One rule of `filter_id`, created in `traffic_direction` at `rule_number`, and the id it was
/// minted with.
async fn created_rule(
    case: &str,
    router: &MultiServiceRouter,
    filter_id: &str,
    traffic_direction: &str,
    rule_number: i32,
) -> String {
    let body = ok(
        case,
        router,
        "CreateTrafficMirrorFilterRule",
        &rule_params(filter_id, traffic_direction, rule_number, "accept"),
    )
    .await;
    let reported = document(case, &body);
    let rule = reported
        .descendants()
        .find(|node| node.is_element() && child(*node, "ruleNumber").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no reported rule in {body}"));
    child_text(rule, "trafficMirrorFilterRuleId")
        .unwrap_or_else(|| panic!("case {case:?}: the create must report the rule's id: {body}"))
}

/// A CREATE at a rule number the direction already holds says that the number is in use,
/// whichever number and whichever direction — and however the rest of the request reads.
#[tokio::test]
async fn a_create_at_a_held_rule_number_says_the_number_is_in_use() {
    for traffic_direction in TRAFFIC_DIRECTIONS {
        for rule_number in COLLIDING_RULE_NUMBERS {
            let router = emulator();
            let case = format!("a second {traffic_direction} rule at {rule_number}");
            let filter_id = created_filter(&case, &router).await;
            created_rule(&case, &router, &filter_id, traffic_direction, *rule_number).await;

            // The rows differ along what the second create changes beside the number: nothing at
            // all, and the action — one number in one direction names one rule however the rest
            // of the request reads.
            for rule_action in ec2::ops::types::TRAFFIC_MIRROR_RULE_ACTION_VALUES {
                let case = format!("{case}, repeated with {rule_action}");
                assert_refusal(
                    &case,
                    &router,
                    "CreateTrafficMirrorFilterRule",
                    &rule_params(&filter_id, traffic_direction, *rule_number, rule_action),
                    TRAFFIC_MIRROR_FILTER_RULE_ALREADY_EXISTS,
                    &rule_number_in_use_message(*rule_number),
                )
                .await;
            }
        }
    }
}

/// A MODIFY onto a rule number another rule of the direction already holds answers the same
/// class with the same sentence, naming the number the MODIFICATION asked for rather than the one
/// the rule holds.
#[tokio::test]
async fn a_modify_onto_a_held_rule_number_says_the_number_is_in_use() {
    for traffic_direction in TRAFFIC_DIRECTIONS {
        for rule_number in COLLIDING_RULE_NUMBERS {
            let router = emulator();
            let case = format!("a {traffic_direction} rule moved onto {rule_number}");
            let filter_id = created_filter(&case, &router).await;
            created_rule(&case, &router, &filter_id, traffic_direction, *rule_number).await;
            // A second rule of the same direction at a number nothing else holds: the number it
            // is asked to take is the one that collides, and it differs from its own. The
            // neighbour is chosen INSIDE the range a rule number publishes
            // (`ec2::state::MAX_TRAFFIC_MIRROR_FILTER_RULE_NUMBER`), so the row at the ceiling
            // moves down rather than past it.
            let moving = if *rule_number < ec2::state::MAX_TRAFFIC_MIRROR_FILTER_RULE_NUMBER {
                rule_number.saturating_add(1)
            } else {
                rule_number.saturating_sub(1)
            };
            let rule_id =
                created_rule(&case, &router, &filter_id, traffic_direction, moving).await;
            assert_refusal(
                &case,
                &router,
                "ModifyTrafficMirrorFilterRule",
                &[
                    param("TrafficMirrorFilterRuleId", &rule_id),
                    param("RuleNumber", &rule_number.to_string()),
                ],
                TRAFFIC_MIRROR_FILTER_RULE_ALREADY_EXISTS,
                &rule_number_in_use_message(*rule_number),
            )
            .await;
        }
    }
}

/// The same rule number in the OTHER direction is a separate numbered set, so it is not in use:
/// the refusal above is about the number being taken in that direction and not about the number
/// itself.
#[tokio::test]
async fn the_same_rule_number_in_the_other_direction_is_not_in_use() {
    for rule_number in COLLIDING_RULE_NUMBERS {
        let router = emulator();
        let case = format!("{rule_number} in each direction");
        let filter_id = created_filter(&case, &router).await;
        for traffic_direction in TRAFFIC_DIRECTIONS {
            created_rule(&case, &router, &filter_id, traffic_direction, *rule_number).await;
        }
    }
}
