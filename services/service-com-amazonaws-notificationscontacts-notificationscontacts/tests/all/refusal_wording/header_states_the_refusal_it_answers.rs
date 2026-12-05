// SPDX-License-Identifier: CC0-1.0

//! The refusal an ARN-addressed operation's own module header STATES, against the one its
//! handler answers.
//!
//! The rule under test: every operation of this service that resolves a resource by the ARN
//! its request carries states, in its handler module's hand-written header, the refusal it
//! answers for a well-formed ARN naming no stored resource — and states the refusal that
//! operation actually answers. Two planes serve those operations and they refuse
//! differently: the ARN-addressed TAG operations are served by the shared tagging frontend
//! in front of this service, which answers its own unmodelled code, while the operations
//! this service resolves itself answer the not-found shape the model declares. A header that
//! names the other plane's shape, without marking it as the one that is NOT answered, tells
//! a reader — and the next editor of the file — the opposite of what the handler does.
//!
//! The expectation is READ OFF THE WIRE: each row drives its operation end-to-end on a
//! well-formed ARN the store does not hold, then compares the shape its header claims with
//! the shape the answer carries. No hand-written per-operation table decides which plane is
//! right, so a header and a handler can only agree by both being about the same refusal.
//!
//! The rows are every ARN-addressed operation the SHIPPED MODEL binds — found by its input
//! carrying a member that targets `EmailContactArn`, so an operation added later cannot
//! escape the rule — and they differ along what the rule generalises over: the plane (the
//! tag plane, the contact plane), the HTTP method (GET, POST, PUT, DELETE), where the
//! request carries its arguments (a body, a query string, a second path label, nothing at
//! all), and the ARN itself, whose id and whose account both vary.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use service_com_amazonaws_notificationscontacts_notificationscontacts::state::CONTACT_ID_LEN;

use crate::email_contacts::{call, create_ok, emulator, error_code, label, unknown_arn, Emulator};
use crate::resource_tags::TAGGING_NOT_FOUND_STATUS;
use crate::tag_mutation_success_status::{bound_operations, model, NAMESPACE};

/// How a header names the code the shared tagging frontend answers. The leading backtick is
/// what tells this mention apart from `ResourceNotFoundException`, which ends in the same
/// word.
const FRONTEND_MENTION: &str = "`NotFoundException`";

/// The error code that mention names on the wire.
const FRONTEND_CODE: &str = "NotFoundException";

/// How a header names this service's OWN not-found: by the shape the model declares, or by
/// the status the model gives that shape.
const MODELLED_MENTIONS: [&str; 2] = ["`ResourceNotFoundException`", "modelled 404"];

/// The error code those mentions name on the wire.
const MODELLED_CODE: &str = "ResourceNotFoundException";

/// The word a header marks a shape it does NOT answer with. Upper case, which is how this
/// crate's prose emphasises a negation, so the lower-case "not" of ordinary prose is not one.
const NEGATION: &str = "NOT";

/// The shape id of the ARN every operation under this rule addresses its resource by.
fn arn_shape() -> String {
    format!("{NAMESPACE}EmailContactArn")
}

/// An activation code inside the modelled `Token` pattern `^[a-z0-9]{7}$`
/// (`smithy_query(query="shape",shape="Token")`), so the operation that carries one reaches
/// its handler instead of being refused for the value in its second label.
const WELL_FORMED_CODE: &str = "a1b2c3d";

/// The ids the unresolvable ARNs are built from, one per row, so no two rows ask about the
/// same ARN.
const ARN_SEEDS: [char; 7] = ['k', 'm', '5', 'x', '2', 'w', '9'];

/// An account the emulator mints no ARN in. The modelled pattern admits any 12 digits, so a
/// well-formed ARN in another account is one more ARN only the store can refuse.
const OTHER_ACCOUNT: &str = "210987654321";

/// A well-formed ARN of this service, in `account`, whose id is `seed` repeated: the modelled
/// pattern admits it, so only the store can refuse it.
fn unknown_arn_in(account: &str, seed: char) -> String {
    format!(
        "arn:aws:notifications-contacts::{account}:emailcontact/{}",
        std::iter::repeat_n(seed, CONTACT_ID_LEN).collect::<String>()
    )
}

/// Every operation the service binds whose input addresses a resource by ARN, read from the
/// shipped model rather than listed here.
fn arn_addressed_operations() -> Vec<String> {
    let arn = arn_shape();
    bound_operations()
        .into_iter()
        .filter(|operation| {
            let input = model()["shapes"][format!("{NAMESPACE}{operation}")]["input"]["target"]
                .as_str()
                .unwrap_or_else(|| panic!("case {operation:?}: the model must give it an input"))
                .to_string();
            model()["shapes"][&input]["members"]
                .as_object()
                .is_some_and(|members| {
                    members
                        .values()
                        .any(|member| member["target"].as_str() == Some(arn.as_str()))
                })
        })
        .collect()
}

/// One member of an operation's `@http` trait — the method or the URI template — so no row
/// spells a path of its own.
fn http_member(operation: &str, member: &str) -> String {
    model()["shapes"][format!("{NAMESPACE}{operation}")]["traits"]["smithy.api#http"][member]
        .as_str()
        .unwrap_or_else(|| panic!("case {operation:?}: its @http trait must state {member:?}"))
        .to_string()
}

/// The status the model gives the not-found shape it declares, which is what the operations
/// this service resolves itself answer with.
fn modelled_not_found_status() -> u16 {
    let code = model()["shapes"][format!("{NAMESPACE}{MODELLED_CODE}")]["traits"]
        ["smithy.api#httpError"]
        .as_u64()
        .unwrap_or_else(|| panic!("the model must give {MODELLED_CODE} an @httpError"));
    u16::try_from(code).expect("an @httpError is an HTTP status")
}

/// The handler module one operation lives in, as this crate names its files: one file per
/// operation, the operation name in snake case.
fn handler_file(operation: &str) -> String {
    let mut name = String::new();
    for (index, character) in operation.char_indices() {
        if character.is_ascii_uppercase() {
            if index != 0 {
                name.push('_');
            }
            name.push(character.to_ascii_lowercase());
        } else {
            name.push(character);
        }
    }
    format!("{name}.rs")
}

/// The HAND-WRITTEN header of a handler module: the doc lines between its `@op` line and its
/// first `##` heading, joined into one string so a sentence wrapped over several lines is one
/// sentence again. The generated contract that follows the first heading lists every error
/// the MODEL declares, which is a different claim from the one this suite is about, so it is
/// deliberately left out.
fn header(file: &str) -> String {
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/ops")
        .join(file);
    let source = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("reading {}: {error}", path.display()));
    let mut lines = source
        .lines()
        .skip_while(|line| !line.trim_start().starts_with("//! @op "));
    assert!(
        lines.next().is_some(),
        "src/ops/{file} must carry an @op line, which is where its header starts"
    );
    let mut prose = String::new();
    for line in lines {
        let Some(text) = line.trim_start().strip_prefix("//!") else {
            break;
        };
        let text = text.trim();
        if text.starts_with("##") || text == "---" {
            break;
        }
        if text.is_empty() {
            continue;
        }
        if !prose.is_empty() {
            prose.push(' ');
        }
        prose.push_str(text);
    }
    prose
}

/// Every not-found code a header CLAIMS its operation answers: one it mentions and does not
/// mark as the code it does not answer.
///
/// A mention is read per sentence, because a negation belongs to the sentence it is in, and
/// it is negated when the text from the previous mention of that sentence up to this one
/// carries [`NEGATION`] — which is how a header says one code is answered and names the
/// other as the one that is not.
fn claimed_codes(header: &str) -> BTreeSet<String> {
    let mut claimed = BTreeSet::new();
    for sentence in header.split(". ") {
        let mut mentions: Vec<(usize, usize, &str)> = Vec::new();
        for (needle, code) in std::iter::once((FRONTEND_MENTION, FRONTEND_CODE))
            .chain(MODELLED_MENTIONS.iter().map(|needle| (*needle, MODELLED_CODE)))
        {
            let mut from = 0;
            while let Some(found) = sentence[from..].find(needle) {
                let start = from + found;
                mentions.push((start, start + needle.len(), code));
                from = start + needle.len();
            }
        }
        mentions.sort_unstable();
        let mut previous_end = 0;
        for (start, end, code) in mentions {
            let negated = sentence[previous_end..start]
                .split(|character: char| !character.is_ascii_alphanumeric())
                .any(|word| word == NEGATION);
            if !negated {
                claimed.insert(code.to_string());
            }
            previous_end = end;
        }
    }
    claimed
}

/// Drive one operation on `arn` end-to-end, through the method and URI its own `@http` trait
/// states, and answer the status and body it refused with. Each operation's REQUIRED
/// arguments are supplied here, so a request reaches the handler rather than the constraint
/// walk in front of it.
async fn refusal(em: &Emulator, operation: &str, arn: &str) -> (u16, Value) {
    let method = http_member(operation, "method");
    let uri = http_member(operation, "uri")
        .replace("{arn}", &label(arn))
        .replace("{code}", WELL_FORMED_CODE);
    match operation {
        "TagResource" => {
            call(
                em,
                &method,
                &uri,
                Some(&json!({ "tags": { "team": "infra" } })),
            )
            .await
        }
        "UntagResource" => call(em, &method, &format!("{uri}?tagKeys=team"), None).await,
        "ActivateEmailContact"
        | "DeleteEmailContact"
        | "GetEmailContact"
        | "ListTagsForResource"
        | "SendActivationCode" => call(em, &method, &uri, None).await,
        other => panic!(
            "case {other:?}: every ARN-addressed operation needs its required arguments here, \
             so a new one cannot escape this rule"
        ),
    }
}

#[tokio::test]
async fn every_arn_addressed_header_states_the_refusal_its_handler_answers() {
    let operations = arn_addressed_operations();
    assert!(
        operations.len() >= 4,
        "the model must bind the ARN-addressed operations this rule spans, got {operations:?}"
    );

    let mut answered_codes: BTreeSet<String> = BTreeSet::new();
    for (index, operation) in operations.iter().enumerate() {
        let file = handler_file(operation);
        let stated = header(&file);
        assert!(
            !stated.is_empty(),
            "case {operation:?}: src/ops/{file} must carry a header of its own"
        );
        let claimed = claimed_codes(&stated);
        assert!(
            !claimed.is_empty(),
            "case {operation:?}: src/ops/{file}'s header must state the refusal this operation \
             answers for an ARN naming no stored resource, got none in {stated:?}"
        );

        // The same operation on two unresolvable ARNs: one in the account this emulator mints
        // ARNs in, one in another account the modelled pattern admits.
        let seed = ARN_SEEDS[index % ARN_SEEDS.len()];
        for arn in [unknown_arn(seed), unknown_arn_in(OTHER_ACCOUNT, seed)] {
            let em = emulator();
            // A contact the store DOES hold, so every refusal below is about an ARN that
            // resolves to nothing rather than about an empty store.
            let stored = create_ok(&em, "header-contract", "header-contract@example.com").await;
            assert_ne!(
                arn, stored,
                "case {operation:?}: the ARN under test must be one the store does not hold"
            );

            let case = format!("{operation} on {arn}");
            let (status, body) = refusal(&em, operation, &arn).await;
            let code = error_code(&body);
            let expected_status = if code == FRONTEND_CODE {
                TAGGING_NOT_FOUND_STATUS
            } else {
                modelled_not_found_status()
            };
            assert_eq!(
                status, expected_status,
                "case {case:?}: an ARN naming no stored resource is refused {expected_status}, \
                 got {status} / {body:?}"
            );
            assert_eq!(
                claimed,
                BTreeSet::from([code.clone()]),
                "case {case:?}: src/ops/{file}'s header states {claimed:?} as the refusal it \
                 answers, but the wire answers {code:?} at {status}"
            );
            answered_codes.insert(code);
        }
    }

    // Both planes have to be in the table, or the rule is only half asserted: a table of one
    // plane's rows would pass against handlers that all refused the same way.
    for code in [FRONTEND_CODE, MODELLED_CODE] {
        assert!(
            answered_codes.contains(code),
            "the rows must span both planes, so one of them must answer {code:?}, got \
             {answered_codes:?}"
        );
    }
}
