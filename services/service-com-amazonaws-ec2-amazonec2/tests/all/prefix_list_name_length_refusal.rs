// SPDX-License-Identifier: CC0-1.0

//! How a MANAGED PREFIX LIST's name is held to its documented length, driven over the wire the
//! service speaks (`ec2Query`: an `application/x-www-form-urlencoded` POST answered with XML,
//! README.md / OPERATIONS.md "Wire protocol").
//!
//! The rule under test: "a name for the prefix list. Constraints: Up to 255 characters in
//! length" (`CreateManagedPrefixListRequest$PrefixListName`) — a name of at most that many
//! CHARACTERS is accepted and read back off the list, and a longer one is refused with EC2's
//! `InvalidParameterValue` and the sentence EC2 words for a name that is too long, which states
//! the documented ceiling in parentheses. The bound is a fact of a prefix list NAME rather than
//! of the operation that writes one, so the create and the modify that renames a list are held
//! to it in the same words.
//!
//! The rows span what that generalises over: how far from the bound the name is (one character,
//! exactly the bound, one past it, far past it), whether its characters are one byte or several
//! (the bound counts characters, not bytes), and which of the two operations carries it.

use std::time::Duration;

use ec2::ops::modify_managed_prefix_list::managed_prefix_list_entries::PREFIX_LIST_STATES_ADMITTING_A_REVISION;
use ec2::state::{
    INVALID_PARAMETER_VALUE, MAX_PREFIX_LIST_NAME_CHARS, PREFIX_LIST_ADDRESS_FAMILY_IPV4,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code, error_message, indexed};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The sentence AWS refuses an over-long prefix list name with. Written out here rather than
/// built from the crate's own template, so the test pins the WORDS a client reads and not the
/// code that produces them; the only variable part is the documented ceiling.
fn too_long_sentence() -> String {
    format!(
        "The prefix list name is too long. A prefix list name can be up to \
         ({MAX_PREFIX_LIST_NAME_CHARS}) characters in length."
    )
}

/// A character outside ASCII, so a name built from it carries more BYTES than characters: the
/// bound counts characters, and this is what tells the two readings apart.
const MULTI_BYTE_CHARACTER: char = 'é';

/// How long a poll waits for a move the clock owes a prefix list: far above the span the
/// service gives one, so a loaded host still reaches the state, and nothing is asserted about
/// how long it actually took.
const CLOCK_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits between two looks at the list.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// One form field.
fn param(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// One call of `action` signed for the Region above.
async fn invoke(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// The form fields a create carries beside the name: the family and the maximum size, which
/// every row holds equal so the NAME is the one thing a row varies.
fn create_params(name: &str) -> Vec<(String, String)> {
    vec![
        param("PrefixListName", name),
        param("AddressFamily", PREFIX_LIST_ADDRESS_FAMILY_IPV4),
        param("MaxEntries", "4"),
    ]
}

/// A name of `characters` repetitions of `character`.
fn name_of(character: char, characters: usize) -> String {
    std::iter::repeat_n(character, characters).collect()
}

/// The name `DescribeManagedPrefixLists` reports for the list `prefix_list_id` — what a LATER
/// caller sees, which is what a create or a rename has to have stored.
async fn described_name(case: &str, router: &MultiServiceRouter, prefix_list_id: &str) -> String {
    let (status, body) = invoke(
        router,
        "DescribeManagedPrefixLists",
        &indexed("PrefixListId", &[prefix_list_id]),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from the describe, got {status} with body {body}"
    );
    element(&body, "prefixListName")
        .unwrap_or_else(|| panic!("case {case:?}: the described list reports a name: {body}"))
}

/// The state that describe reports for the list, read through the same call — which is what
/// MATERIALISES a move the clock already owed it.
async fn described_state(case: &str, router: &MultiServiceRouter, prefix_list_id: &str) -> String {
    let (status, body) = invoke(
        router,
        "DescribeManagedPrefixLists",
        &indexed("PrefixListId", &[prefix_list_id]),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from the describe, got {status} with body {body}"
    );
    element(&body, "state")
        .unwrap_or_else(|| panic!("case {case:?}: the described list reports a state: {body}"))
}

/// Look until the list `prefix_list_id` has SETTLED — one of the states a revision may be
/// asked of it in — or a generous deadline passes: the clock owes that move whether or not
/// anybody calls, so the condition is what this waits for rather than a span of time.
async fn poll_until_settled(case: &str, router: &MultiServiceRouter, prefix_list_id: &str) {
    let deadline = std::time::Instant::now() + CLOCK_DEADLINE;
    loop {
        let reported = described_state(case, router, prefix_list_id).await;
        if PREFIX_LIST_STATES_ADMITTING_A_REVISION.contains(&reported.as_str()) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: expected the list {prefix_list_id} to settle into one of \
             {PREFIX_LIST_STATES_ADMITTING_A_REVISION:?}, got {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One name a row sends, and whether the service accepts it.
struct Row {
    case: &'static str,
    /// The name itself.
    name: String,
    /// Whether a name of this length is within the documented bound.
    accepted: bool,
}

/// Every name the rule is asserted over: the bound, either side of it, far past it, and the
/// same lengths in characters that take several bytes each.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a one-character name",
            name: "x".to_string(),
            accepted: true,
        },
        Row {
            case: "a name of exactly the documented maximum",
            name: name_of('n', MAX_PREFIX_LIST_NAME_CHARS),
            accepted: true,
        },
        Row {
            case: "a name of multi-byte characters at exactly the maximum",
            name: name_of(MULTI_BYTE_CHARACTER, MAX_PREFIX_LIST_NAME_CHARS),
            accepted: true,
        },
        Row {
            case: "a name one character past the maximum",
            name: name_of('n', MAX_PREFIX_LIST_NAME_CHARS + 1),
            accepted: false,
        },
        Row {
            case: "a name of multi-byte characters one past the maximum",
            name: name_of(MULTI_BYTE_CHARACTER, MAX_PREFIX_LIST_NAME_CHARS + 1),
            accepted: false,
        },
        Row {
            case: "a name far past the maximum",
            name: name_of('n', MAX_PREFIX_LIST_NAME_CHARS * 8),
            accepted: false,
        },
    ]
}

/// THE RULE on the create: a name within the documented bound is stored and read back, and a
/// longer one is refused with EC2's code and EC2's sentence, storing nothing.
#[tokio::test]
async fn creating_a_prefix_list_holds_its_name_to_the_documented_length() {
    let (router, _engine) = super::ec2_query::emulator();
    for row in rows() {
        let case = row.case;
        let (status, body) = invoke(&router, "CreateManagedPrefixList", &create_params(&row.name))
            .await;
        if row.accepted {
            assert_eq!(
                status, 200,
                "case {case:?}: a name of {} characters is within the bound, got {status} with \
                 body {body}",
                row.name.chars().count()
            );
            let prefix_list_id = element(&body, "prefixListId").unwrap_or_else(|| {
                panic!("case {case:?}: the created list reports an id: {body}")
            });
            let described = described_name(case, &router, &prefix_list_id).await;
            assert_eq!(
                described, row.name,
                "case {case:?}: expected the describe to report the name the create stored, got \
                 a name of {} characters",
                described.chars().count()
            );
            continue;
        }
        assert_eq!(
            status, 400,
            "case {case:?}: a name of {} characters is past the bound, got {status} with body \
             {body}",
            row.name.chars().count()
        );
        assert_eq!(
            error_code(&body),
            INVALID_PARAMETER_VALUE,
            "case {case:?}: expected {INVALID_PARAMETER_VALUE}, got body {body}"
        );
        assert_eq!(
            error_message(&body),
            too_long_sentence(),
            "case {case:?}: expected the sentence AWS words for a name that is too long, got \
             body {body}"
        );
    }
}

/// THE SAME RULE on the modify: renaming a list is held to the same bound, in the same words,
/// and a refused rename leaves the name the list already carried.
#[tokio::test]
async fn renaming_a_prefix_list_holds_its_name_to_the_same_length() {
    let (router, _engine) = super::ec2_query::emulator();
    let case = "the list every rename is aimed at";
    let (status, body) =
        invoke(&router, "CreateManagedPrefixList", &create_params("the-original-name")).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from the create, got {status} with body {body}"
    );
    let prefix_list_id = element(&body, "prefixListId")
        .unwrap_or_else(|| panic!("case {case:?}: the created list reports an id: {body}"));

    let mut carried = "the-original-name".to_string();
    for row in rows() {
        let case = row.case;
        // A revision starts from a SETTLED list — an accepted rename leaves this one moving
        // again — so the suite looks for the state the clock owes it before each attempt.
        poll_until_settled(case, &router, &prefix_list_id).await;
        let (status, body) = invoke(
            &router,
            "ModifyManagedPrefixList",
            &[
                param("PrefixListId", &prefix_list_id),
                param("PrefixListName", &row.name),
            ],
        )
        .await;
        if row.accepted {
            assert_eq!(
                status, 200,
                "case {case:?}: a name of {} characters is within the bound, got {status} with \
                 body {body}",
                row.name.chars().count()
            );
            carried = row.name.clone();
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: a name of {} characters is past the bound, got {status} with \
                 body {body}",
                row.name.chars().count()
            );
            assert_eq!(
                error_code(&body),
                INVALID_PARAMETER_VALUE,
                "case {case:?}: expected {INVALID_PARAMETER_VALUE}, got body {body}"
            );
            assert_eq!(
                error_message(&body),
                too_long_sentence(),
                "case {case:?}: expected the sentence AWS words for a name that is too long, \
                 got body {body}"
            );
        }
        let described = described_name(case, &router, &prefix_list_id).await;
        assert_eq!(
            described, carried,
            "case {case:?}: expected the list to carry the last accepted name, got a name of {} \
             characters",
            described.chars().count()
        );
    }
}
