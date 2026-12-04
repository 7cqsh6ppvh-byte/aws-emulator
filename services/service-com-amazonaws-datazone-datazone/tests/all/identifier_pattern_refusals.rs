// SPDX-License-Identifier: CC0-1.0

//! Whether a DataZone refusal of the INPUT states the value it refused.
//!
//! RULE 1 — a `@pattern` violation: the clause withholds that value and names the member
//! alone when the member holds an OPAQUE value — one whose modelled pattern, anchored at
//! both ends, admits nothing but a run of a single character class, so the constraint says
//! only which characters the value is drawn from (a generated resource identifier, a client
//! token) — and shows it when the pattern states structure of its own (a literal prefix, an
//! alternation, several terms).
//!
//! RULE 2 — an ABSENT member: a request that does not carry a member the model requires is
//! refused with a clause naming that member alone, with no value token at all, because
//! there is no value of it to state.
//!
//! Everything else about the sentence is the one envelope every DataZone constraint refusal
//! is worded by: the count, the member the clause names, and the modelled pattern in
//! whole-value form.
//!
//! The rows differ along what each rule generalises over: which shape the member targets,
//! which operation takes it, where it arrives (a path label or the body), what is wrong
//! with the value sent (a dot, a space, a control character, punctuation, a run longer than
//! the bound) — and, as the contrast RULE 1 turns on, a member whose pattern states
//! structure of its own, whose value is shown.
//!
//! The harness (`Emulator`, `Answer`) is the one every suite in this crate drives the
//! service with.

use crate::harness::Emulator;
use serde_json::{json, Value};

/// A well-formed `DomainId` (`^dzd[-_][a-zA-Z0-9_-]{1,36}$`, smithy_query shape="DomainId")
/// that names no domain in the store: a refusal of the INPUT is answered before any handler
/// runs, so no row here needs a domain to exist.
const DOMAIN: &str = "dzd_identifierrefusals0";

/// A well-formed `ProjectId` (`^[a-zA-Z0-9_-]{1,36}$`, smithy_query shape="ProjectId"), for
/// the rows whose offending member is some OTHER member of the same request.
const PROJECT: &str = "projectidentifierrefusals";

/// A well-formed `NotebookId` (`^[a-zA-Z0-9_-]{1,36}$`, smithy_query shape="NotebookId").
const NOTEBOOK: &str = "notebookidentifierrefusals";

/// A well-formed `NotebookRunId` (`^[a-zA-Z0-9_-]{1,36}$`, smithy_query
/// shape="NotebookRunId").
const NOTEBOOK_RUN: &str = "notebookrunidentifierrefus";

/// The reported form of every opaque identifier shape named below: `^[a-zA-Z0-9_-]{1,36}$`
/// with its outer anchors dropped (smithy_query(query="shape",
/// shape="NotebookRunId,NotebookId,ProjectId,MetadataGenerationRunIdentifier,AssetIdentifier")).
const REPORTED_IDENTIFIER_PATTERN: &str = "[a-zA-Z0-9_-]{1,36}";

/// The reported form of `ClientToken`'s modelled pattern `^[\x21-\x7E]+$` — the printable
/// ASCII characters, repeated — with its outer anchors dropped (smithy_query(query="shape",
/// shape="ClientToken")).
const REPORTED_TOKEN_PATTERN: &str = r"[\x21-\x7E]+";

/// One refused call: how it is addressed, the member whose `@pattern` it violates, the value
/// it sent for that member, whether the clause shows that value, and the reported pattern it
/// names.
struct Row {
    case: &'static str,
    method: &'static str,
    uri: String,
    body: Option<Value>,
    member: &'static str,
    rejected: &'static str,
    shown: bool,
    reported_pattern: &'static str,
}

/// The `message` a refusal of ONE member that violated its `@pattern` carries: fixed text
/// whose only variable parts are the member, the reported expression, and the value when
/// the member is one whose value is shown.
fn expected_message(member: &str, shown: Option<&str>, reported_pattern: &str) -> String {
    let value = match shown {
        Some(value) => format!("Value '{value}' "),
        None => "Value ".to_string(),
    };
    format!(
        "1 validation error detected: {value}at '{member}' failed to satisfy constraint: \
         Member must satisfy regular expression pattern: {reported_pattern}"
    )
}

/// Every call this rule is asserted over. SOURCE for each member's binding and modelled
/// pattern: `smithy_query(query="operation",
/// operation="StopNotebookRun,StartNotebookRun,GetNotebookRun,CancelMetadataGenerationRun,GetProject,GetAsset")`.
fn rows() -> Vec<Row> {
    vec![
        // `NotebookRunId` in a path label, on the two operations that take it.
        Row {
            case: "a notebook run identifier with dots (StopNotebookRun)",
            method: "PUT",
            uri: format!("/v2/domains/{DOMAIN}/notebook-runs/run.with.dots/stop"),
            body: None,
            member: "identifier",
            rejected: "run.with.dots",
            shown: false,
            reported_pattern: REPORTED_IDENTIFIER_PATTERN,
        },
        Row {
            case: "a notebook run identifier with punctuation (GetNotebookRun)",
            method: "GET",
            uri: format!("/v2/domains/{DOMAIN}/notebook-runs/run!"),
            body: None,
            member: "identifier",
            rejected: "run!",
            shown: false,
            reported_pattern: REPORTED_IDENTIFIER_PATTERN,
        },
        // `NotebookId` and `ProjectId` in the BODY of the same operation: whichever body
        // member is the offending one, the clause reads the same way.
        Row {
            case: "a notebook identifier with dots in the body (StartNotebookRun)",
            method: "POST",
            uri: format!("/v2/domains/{DOMAIN}/notebook-runs"),
            body: Some(json!({
                "notebookIdentifier": "notebook.with.dots",
                "owningProjectIdentifier": PROJECT,
            })),
            member: "notebookIdentifier",
            rejected: "notebook.with.dots",
            shown: false,
            reported_pattern: REPORTED_IDENTIFIER_PATTERN,
        },
        Row {
            case: "a project identifier with a space in the body (StartNotebookRun)",
            method: "POST",
            uri: format!("/v2/domains/{DOMAIN}/notebook-runs"),
            body: Some(json!({
                "notebookIdentifier": NOTEBOOK,
                "owningProjectIdentifier": "owning project",
            })),
            member: "owningProjectIdentifier",
            rejected: "owning project",
            shown: false,
            reported_pattern: REPORTED_IDENTIFIER_PATTERN,
        },
        // Other identifier shapes of the same form, on operations of other resources: a
        // metadata generation run, a project and an asset.
        Row {
            case: "a metadata generation run identifier with dots (CancelMetadataGenerationRun)",
            method: "POST",
            uri: format!("/v2/domains/{DOMAIN}/metadata-generation-runs/mdg.run/cancel"),
            body: None,
            member: "identifier",
            rejected: "mdg.run",
            shown: false,
            reported_pattern: REPORTED_IDENTIFIER_PATTERN,
        },
        Row {
            case: "a project identifier with dots in a path label (GetProject)",
            method: "GET",
            uri: format!("/v2/domains/{DOMAIN}/projects/project.one"),
            body: None,
            member: "identifier",
            rejected: "project.one",
            shown: false,
            reported_pattern: REPORTED_IDENTIFIER_PATTERN,
        },
        // Longer than the bound the repetition states — 37 of the admitted characters, one
        // past `{1,36}` — so the pattern is what the value breaks, with nothing else wrong
        // with it.
        Row {
            case: "an asset identifier one character past the bound (GetAsset)",
            method: "GET",
            uri: format!("/v2/domains/{DOMAIN}/assets/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
            body: None,
            member: "identifier",
            rejected: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            shown: false,
            reported_pattern: REPORTED_IDENTIFIER_PATTERN,
        },
        // `ClientToken`, a value the CALLER composes rather than one the service generated,
        // and still an opaque one: its pattern says only which characters it is drawn from.
        Row {
            case: "a client token with a space in the body (StopNotebookRun)",
            method: "PUT",
            uri: format!("/v2/domains/{DOMAIN}/notebook-runs/{NOTEBOOK_RUN}/stop"),
            body: Some(json!({ "clientToken": "token with spaces" })),
            member: "clientToken",
            rejected: "token with spaces",
            shown: false,
            reported_pattern: REPORTED_TOKEN_PATTERN,
        },
        Row {
            case: "a client token carrying a control character (StartNotebookRun)",
            method: "POST",
            uri: format!("/v2/domains/{DOMAIN}/notebook-runs"),
            body: Some(json!({
                "notebookIdentifier": NOTEBOOK,
                "owningProjectIdentifier": PROJECT,
                "clientToken": "token\tseparated",
            })),
            member: "clientToken",
            rejected: "token\tseparated",
            shown: false,
            reported_pattern: REPORTED_TOKEN_PATTERN,
        },
        // The CONTRAST the rule turns on: `DomainId` states structure of its own (the `dzd`
        // prefix and its separator), so its value is not opaque to the constraint and IS
        // shown — on a request whose own identifier is well formed, so the domain label is
        // the only member violating its pattern.
        Row {
            case: "a domain identifier with dots, whose value is shown (GetNotebookRun)",
            method: "GET",
            uri: format!("/v2/domains/dzd_bad.scope/notebook-runs/{NOTEBOOK_RUN}"),
            body: None,
            member: "domainIdentifier",
            rejected: "dzd_bad.scope",
            shown: true,
            reported_pattern: "dzd[-_][a-zA-Z0-9_-]{1,36}",
        },
    ]
}

#[tokio::test]
async fn an_opaque_values_pattern_refusal_withholds_the_value_it_refused() {
    let dz = Emulator::new();

    for Row {
        case,
        method,
        uri,
        body,
        member,
        rejected,
        shown,
        reported_pattern,
    } in rows()
    {
        let answer = dz.call(method, &uri, body).await;
        assert_eq!(
            (answer.status, answer.error_code.as_str()),
            (400, "ValidationException"),
            "case {case:?}: a value outside its modelled pattern is refused as input, got {} {:?}",
            answer.status,
            answer.body
        );
        let message = answer.s("message");
        let expected = expected_message(member, shown.then_some(rejected), reported_pattern);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
        assert_eq!(
            message.contains(rejected),
            shown,
            "case {case:?}: the refused value is {}, got {message:?}",
            if shown { "shown" } else { "withheld" }
        );
    }
}

/// One call that leaves out a member the model requires: how it is addressed and the member
/// the clause has to name alone.
struct AbsentRow {
    case: &'static str,
    method: &'static str,
    uri: String,
    body: Option<Value>,
    member: &'static str,
}

/// The `message` a refusal of ONE member the request did not carry states: the envelope over
/// one clause naming the member, with no value token in it.
fn expected_absent_message(member: &str) -> String {
    format!(
        "1 validation error detected: Value at '{member}' failed to satisfy constraint: \
         Member must not be null"
    )
}

#[tokio::test]
async fn an_absent_required_member_is_named_alone() {
    let dz = Emulator::new();

    // SOURCE for which members are `@required`: `smithy_query(query="operation",
    // operation="StartNotebookRun,CreateProject,PostLineageEvent")`. The rows differ along
    // which member is left out and which operation takes it.
    let rows = vec![
        AbsentRow {
            case: "a required identifier of a create (StartNotebookRun)",
            method: "POST",
            uri: format!("/v2/domains/{DOMAIN}/notebook-runs"),
            body: Some(json!({ "owningProjectIdentifier": PROJECT })),
            member: "notebookIdentifier",
        },
        AbsentRow {
            case: "the other required identifier of the same create (StartNotebookRun)",
            method: "POST",
            uri: format!("/v2/domains/{DOMAIN}/notebook-runs"),
            body: Some(json!({ "notebookIdentifier": NOTEBOOK })),
            member: "owningProjectIdentifier",
        },
        AbsentRow {
            case: "a required name, whose member is sensitive (CreateProject)",
            method: "POST",
            uri: format!("/v2/domains/{DOMAIN}/projects"),
            body: Some(json!({ "description": "a project with no name" })),
            member: "name",
        },
    ];

    for AbsentRow {
        case,
        method,
        uri,
        body,
        member,
    } in rows
    {
        let answer = dz.call(method, &uri, body).await;
        assert_eq!(
            (answer.status, answer.error_code.as_str()),
            (400, "ValidationException"),
            "case {case:?}: a request leaving out a required member is refused as input, got \
             {} {:?}",
            answer.status,
            answer.body
        );
        let message = answer.s("message");
        let expected = expected_absent_message(member);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}
