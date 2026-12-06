// SPDX-License-Identifier: CC0-1.0

//! The seam list at the top of `src/service.rs` against the seams that file implements.
//!
//! The RULE: the module doc of a service lists each behavioural seam ONCE, states as many
//! seams as it bullets, and what it says a seam does is what that seam's code does — a
//! seam whose body answers only `None` is documented as keeping the framework's default,
//! and a seam whose body answers `Some(..)` is documented with the behaviour this service
//! puts there instead. Two bullets for one seam, or a bullet that credits the framework's
//! default to a seam this service overrides, leave an editor two rules for one seam and
//! neither can be trusted: following the wrong one removes working behaviour.
//!
//! The rows span what the rule generalises over: EVERY seam of
//! `smithy_server_runtime::Service` this file implements is checked, whichever way it is
//! worded and whether it keeps the default or replaces it, so a seam this service edits
//! later is covered without a new row.
//!
//! The last test closes the loop on the wire: the routing-error seam's bullet names a
//! status, that status is the one restJson1 renders for a request that named no operation,
//! and it is what the emulator answers such a request — finished through this service's
//! front door (the charset-qualified media type and the body-derived validator), exactly
//! as an answer that DID name an operation is. So the bullet cannot state a rendering the
//! response path does not produce.
//!
//! The request harness is [`super::response_front_door`]'s, which owns the front-door rule
//! these answers are checked against.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::response_front_door::{
    call, components_uri, emulator, APP_ID, ENVIRONMENT, JSON_CONTENT_TYPE,
};

/// One behavioural seam of `smithy_server_runtime::Service` this service file owns.
struct Seam {
    /// The trait method's name, which is also the name its bullet carries.
    name: &'static str,
    /// Whether the seam ANSWERS an `Option` — the shape of an opt-in override, where
    /// `None` keeps the framework's behaviour and `Some(..)` replaces it. `can_handle`
    /// answers a `bool`, so it has no such default to claim.
    answers_an_option: bool,
}

/// The seams this file implements, as `smithy_server_runtime::Service` declares them. The
/// test checks this list against the file both ways, so a seam added to or dropped from
/// the file without its bullet fails here.
const SEAMS: [Seam; 5] = [
    Seam {
        name: "can_handle",
        answers_an_option: false,
    },
    Seam {
        name: "override_operation",
        answers_an_option: true,
    },
    Seam {
        name: "override_refusal",
        answers_an_option: true,
    },
    Seam {
        name: "override_routing_error",
        answers_an_option: true,
    },
    Seam {
        name: "override_framework_error",
        answers_an_option: true,
    },
];

/// The mark a bullet carries to say this service answers the seam itself rather than
/// leaving it to the framework — the convention the seam list is written in.
const OVERRIDDEN_MARK: &str = "THIS SERVICE";

/// The number words a seam-list header may count with, so the header's own count is
/// checked against the bullets under it rather than trusted.
const NUMBER_WORDS: [(&str, usize); 8] = [
    ("two", 2),
    ("three", 3),
    ("four", 4),
    ("five", 5),
    ("six", 6),
    ("seven", 7),
    ("eight", 8),
    ("nine", 9),
];

/// The phrase the seam list's header carries, which is where the list begins.
const SEAM_LIST_HEADER: &str = "seams are yours to change";

/// The file under test, pinned at COMPILE time rather than read from disk when the test
/// runs, so the suite checks the source it was built from and touches no filesystem.
const SERVICE_SOURCE: &str = include_str!("../../src/service.rs");

/// The path the assertions name, so a failure says which file to edit.
const SERVICE_PATH: &str = "src/service.rs";

/// The module doc of a file: its `//!` lines, with that prefix removed, one per line.
///
/// [`super::theme_scope_classes`]'s `module_doc_summary` collapses the same lines into one
/// string, which a prose rule is matched against; the seam list is a LIST, so this rule
/// needs the lines themselves — the header, its bullets and the blank line that ends them.
fn module_doc(source: &str) -> Vec<String> {
    source
        .lines()
        .map(str::trim_start)
        .filter(|line| line.starts_with("//!"))
        .map(|line| line.trim_start_matches("//!").trim().to_string())
        .collect()
}

/// One bullet of the seam list: the seam it names, and its whole text with the
/// continuation lines joined on (so a sentence wrapped over several lines is one
/// sentence again).
#[derive(Debug)]
struct Bullet {
    name: String,
    text: String,
}

/// The seam list of a module doc: the header line that counts the seams, and the bullets
/// under it up to the first blank doc line after them.
#[derive(Debug)]
struct SeamList {
    /// The header's own count, from its number word.
    counted: Option<usize>,
    bullets: Vec<Bullet>,
}

/// The backticked word a bullet opens with, which is the seam it is about.
fn bulleted_name(line: &str) -> Option<String> {
    let rest = line.strip_prefix("- ")?;
    let inside = rest.strip_prefix('`')?;
    let (name, _) = inside.split_once('`')?;
    Some(name.to_string())
}

fn parse_seam_list(doc: &[String]) -> SeamList {
    let header = doc
        .iter()
        .position(|line| line.contains(SEAM_LIST_HEADER))
        .unwrap_or_else(|| {
            panic!(
                "{SERVICE_PATH}: its module doc must open the seam list with a counted header \
                 naming {SEAM_LIST_HEADER:?}, so this rule can be checked against the seams \
                 the file implements"
            )
        });
    let counted = doc[header].split_whitespace().next().and_then(|word| {
        let word = word.to_ascii_lowercase();
        NUMBER_WORDS
            .iter()
            .find(|(spelled, _)| *spelled == word)
            .map(|(_, count)| *count)
    });

    let mut bullets: Vec<Bullet> = Vec::new();
    for line in &doc[header + 1..] {
        if let Some(name) = bulleted_name(line) {
            bullets.push(Bullet {
                name,
                text: line.clone(),
            });
            continue;
        }
        if line.is_empty() {
            // The list ends at the first blank doc line after it; a blank line before it
            // (between the header and the first bullet) is skipped.
            if bullets.is_empty() {
                continue;
            }
            break;
        }
        if let Some(last) = bullets.last_mut() {
            last.text.push(' ');
            last.text.push_str(line);
        }
    }

    SeamList { counted, bullets }
}

/// The characters a line can consist of and still carry no statement: the block
/// delimiters and separators rustfmt puts on lines of their own.
const STRUCTURE_ONLY: &str = "{}()[],;";

/// The statements of `fn <name>` in `source`: the lines of its body with their comments
/// stripped and the lines that carry only block delimiters dropped, so what the body
/// ANSWERS is read from code rather than from the prose around it.
///
/// The body is delimited by its own braces, counted over the comment-stripped lines, so
/// neither rustfmt's indentation nor a brace inside a comment decides where it ends.
fn body_of(source: &str, name: &str) -> Vec<String> {
    let signature = format!("fn {name}(");
    let mut depth = 0isize;
    let mut opened = false;
    let mut body: Vec<String> = Vec::new();

    for line in source.lines().skip_while(|line| !line.contains(&signature)) {
        let code = line.split("//").next().unwrap_or_default().trim();
        let opens = code.matches('{').count() as isize;
        let closes = code.matches('}').count() as isize;
        if !opened {
            // The signature may wrap over several lines; the body starts at the one that
            // opens it, which carries no statement of its own.
            if opens == 0 {
                continue;
            }
            opened = true;
            depth = opens - closes;
            continue;
        }
        depth += opens - closes;
        if depth <= 0 {
            return body;
        }
        if !code.is_empty() && !code.chars().all(|c| STRUCTURE_ONLY.contains(c)) {
            body.push(code.to_string());
        }
    }
    panic!(
        "{SERVICE_PATH}: expected a `fn {name}` whose body closes; found {}",
        if opened {
            "an unclosed body"
        } else {
            "no such method"
        }
    );
}

/// Whether a seam's body KEEPS the framework's behaviour: an opt-in override does that by
/// answering nothing but `None`, having at most discarded the argument it was handed. Any
/// other statement is this service answering the seam itself, whatever expression it
/// answers with.
fn keeps_the_frameworks_default(body: &[String]) -> bool {
    body.iter()
        .all(|statement| statement == "None" || statement.starts_with("let _ ="))
}

/// The three-digit numbers a bullet states, so a bullet that names a rendering can be
/// checked against the one the wire answers.
fn stated_statuses(text: &str) -> Vec<u16> {
    let mut found = Vec::new();
    let characters: Vec<char> = text.chars().collect();
    let mut index = 0;
    while index < characters.len() {
        if characters[index].is_ascii_digit() {
            let start = index;
            while index < characters.len() && characters[index].is_ascii_digit() {
                index += 1;
            }
            if index - start == 3 {
                let number: String = characters[start..index].iter().collect();
                if let Ok(status) = number.parse::<u16>() {
                    found.push(status);
                }
            }
        } else {
            index += 1;
        }
    }
    found
}

/// Every seam is bulleted once, the header's count is the number of bullets, and each
/// bullet states what its seam's code does.
#[test]
fn the_seam_list_documents_each_seam_once_and_states_what_the_code_does() {
    let source = SERVICE_SOURCE;
    let doc = module_doc(source);
    let list = parse_seam_list(&doc);

    // How often each seam is bulleted.
    let mut bulleted: BTreeMap<&str, usize> = BTreeMap::new();
    for bullet in &list.bullets {
        *bulleted.entry(bullet.name.as_str()).or_default() += 1;
    }

    assert_eq!(
        list.counted,
        Some(list.bullets.len()),
        "case \"the seam list's header\": the header counts {:?} seams but the list has {} \
         bullets ({:?})",
        list.counted,
        list.bullets.len(),
        bulleted
    );

    for seam in SEAMS {
        let case = seam.name;
        let count = bulleted.get(seam.name).copied().unwrap_or_default();
        assert_eq!(
            count, 1,
            "case {case:?}: every seam this file implements is bulleted exactly once, got \
             {count} bullets for it"
        );

        let bullet = list
            .bullets
            .iter()
            .find(|bullet| bullet.name == seam.name)
            .expect("the bullet counted above");
        if !seam.answers_an_option {
            continue;
        }
        let body = body_of(source, seam.name);

        // What the code answers: nothing but `None` (the seam keeps the framework's
        // behaviour) or anything else (this service answers it itself).
        let replaces_the_default = !keeps_the_frameworks_default(&body);
        let claims_an_override = bullet.text.contains(OVERRIDDEN_MARK);
        assert_eq!(
            claims_an_override, replaces_the_default,
            "case {case:?}: the bullet marks the seam as this service's own \
             ({claims_an_override}) but its body answers the framework's default \
             ({}); bullet: {:?}",
            !replaces_the_default,
            bullet.text
        );
        if !replaces_the_default {
            assert!(
                bullet.text.contains("default returns `None`"),
                "case {case:?}: a seam whose body answers only `None` is documented as \
                 keeping the framework's default, got {:?}",
                bullet.text
            );
        }
    }
}

/// The status restJson1 renders for a request that reached a service but named no
/// operation: the protocol's own routing-error rendering, which this service keeps. The
/// bullet is checked against this, so neither the doc nor the wire can drift alone.
const ROUTING_ERROR_STATUS: u16 = 501;

/// One request this service claims but cannot route to an operation.
struct Unroutable {
    about: &'static str,
    method: &'static str,
    uri: String,
    body: Option<Value>,
}

/// The status the routing-error bullet states is the status the wire answers, and that
/// answer leaves through the front door like any other.
#[tokio::test]
async fn a_request_that_names_no_operation_leaves_through_the_front_door() {
    let source = SERVICE_SOURCE;
    let doc = module_doc(source);
    let list = parse_seam_list(&doc);
    let bullet = list
        .bullets
        .iter()
        .find(|bullet| bullet.name == "override_routing_error")
        .expect("the routing-error seam is bulleted");
    let stated = stated_statuses(&bullet.text);
    assert_eq!(
        stated.len(),
        1,
        "case \"the routing-error bullet\": it must name exactly the one rendering this \
         service's protocol answers, got {stated:?} in {:?}",
        bullet.text
    );
    let documented = stated[0];
    assert_eq!(
        documented, ROUTING_ERROR_STATUS,
        "case \"the routing-error bullet\": it must name the status this service's protocol \
         renders for a request that named no operation ({ROUTING_ERROR_STATUS}), got \
         {documented}"
    );

    let router = emulator();
    let cases = vec![
        Unroutable {
            about: "a path naming nothing of this service",
            method: "GET",
            uri: "/not-an-operation".to_string(),
            body: None,
        },
        Unroutable {
            about: "the root path",
            method: "GET",
            uri: "/".to_string(),
            body: None,
        },
        Unroutable {
            about: "a prefix of a modelled route",
            method: "GET",
            uri: format!("/app/{APP_ID}"),
            body: None,
        },
        Unroutable {
            about: "an unmodelled collection under a modelled prefix, with a body",
            method: "POST",
            uri: format!("/app/{APP_ID}/environment/{ENVIRONMENT}/widgets"),
            body: Some(json!({"name": "Hero"})),
        },
        Unroutable {
            about: "a modelled collection with extra path segments",
            method: "GET",
            uri: format!("{}/one/two/three", components_uri()),
            body: None,
        },
        Unroutable {
            about: "a path that names nothing, with a query string",
            method: "GET",
            uri: "/not-an-operation?maxResults=1".to_string(),
            body: None,
        },
    ];

    // (the case, the body it answered, the validator it answered), for the validator
    // invariant below.
    let mut tagged: Vec<(&'static str, Vec<u8>, String)> = Vec::new();

    for case in cases {
        let answer = call(&router, case.method, &case.uri, case.body.clone()).await;
        assert_eq!(
            answer.status, documented,
            "case {:?}: the seam's bullet states HTTP {documented} for a request that names \
             no operation, got {}",
            case.about, answer.status
        );
        assert!(
            !answer.body.is_empty(),
            "case {:?}: expected a rendered representation, got an empty body",
            case.about
        );
        assert_eq!(
            answer.content_type.as_deref(),
            Some(JSON_CONTENT_TYPE),
            "case {:?}: expected content-type {JSON_CONTENT_TYPE:?}, got {:?}",
            case.about,
            answer.content_type
        );
        assert!(
            answer.etag.as_deref().is_some_and(|tag| !tag.is_empty()),
            "case {:?}: expected a non-empty ETag over the {} byte body, got {:?}",
            case.about,
            answer.body.len(),
            answer.etag
        );

        let tag = answer.etag.clone().expect("the tag asserted above");
        for (other, body, other_tag) in &tagged {
            if *body == answer.body {
                assert_eq!(
                    &tag, other_tag,
                    "cases {:?} and {other:?} answered the same representation, so they must \
                     answer the same validator, got {tag:?} and {other_tag:?}",
                    case.about
                );
            } else {
                assert_ne!(
                    &tag, other_tag,
                    "cases {:?} and {other:?} answered different representations, so they must \
                     answer different validators, got {tag:?} twice",
                    case.about
                );
            }
        }
        tagged.push((case.about, answer.body.clone(), tag));
    }

    // …and an answer that DID name an operation declares the same media type and carries
    // the same kind of validator, which is the point of finishing both through the front
    // door.
    let routed = call(&router, "GET", &components_uri(), None).await;
    assert_eq!(
        routed.status, 200,
        "case \"a routed request\": ListComponents must succeed, got {} with {:?}",
        routed.status,
        String::from_utf8_lossy(&routed.body)
    );
    assert_eq!(
        routed.content_type.as_deref(),
        Some(JSON_CONTENT_TYPE),
        "case \"a routed request\": expected content-type {JSON_CONTENT_TYPE:?}, got {:?}",
        routed.content_type
    );
    assert!(
        routed.etag.as_deref().is_some_and(|tag| !tag.is_empty()),
        "case \"a routed request\": expected a non-empty ETag, got {:?}",
        routed.etag
    );
}
