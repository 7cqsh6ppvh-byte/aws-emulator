// SPDX-License-Identifier: CC0-1.0

//! How a `nextToken` of this service's paginated operations has to be SPELLED, end to end
//! over HTTP.
//!
//! The rule under test: a page token names a page only when it is spelled character for
//! character as the token this service mints for that position, so a token that merely
//! decodes to the same app environment, collection and cursor while being spelled some
//! other way — in upper-case hex digits, say — is a token the service never issued and is
//! refused with the modelled `InvalidParameterException` (HTTP 400), exactly as a token of
//! the wrong shape, the wrong app environment or another collection is.
//!
//! All seven paginated operations of this crate (`ListComponents`, `ExportComponents`,
//! `ListForms`, `ExportForms`, `ListThemes`, `ExportThemes`, `ListCodegenJobs`) read their
//! token through the one validator, so each case is driven against every one of them with a
//! token of the collection it pages: how a token must be spelled is a property of the token,
//! not of the operation that reads it.
//!
//! The rows differ in WHICH part of the token is re-spelled (both halves, the cursor half,
//! the scope half, a single digit, the literal prefix) and in which cursor the token
//! carries, because a cursor's hex rendering carries letter digits only from ten upwards: a
//! row whose re-spelling leaves the token identical to the minted one is the minted token,
//! and is served.
//!
//! Every case goes through the router, so it exercises routing, deserialization, the
//! handler, the persisted state and serialization — the same path a client takes.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_amplifyuibuilder_amplifyuibuilder::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service: it is what routes a request here.
const SIGNED_FOR_AMPLIFYUIBUILDER: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/amplifyuibuilder/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The app and backend environment the cases address.
const APP_ID: &str = "d1234abcd";
const ENVIRONMENT: &str = "staging";

/// How a page token of this service is spelled: a literal prefix, then the app-environment
/// and collection digest, then the cursor, both halves in hex. Spelled out here rather than
/// imported, and checked below against a token the service really issued, so a token shape
/// the service does not emit cannot make these cases pass.
const TOKEN_PREFIX: &str = "c-";
const SCOPE_HEX_WIDTH: usize = 8;
const CURSOR_HEX_WIDTH: usize = 16;

/// One emulator: a router carrying only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The error-type discriminator the body carries — `__type`, or the `code` / `Code`
    /// spellings the same JSON error parsers also accept — or the empty string when it
    /// carries none. AmplifyUIBuilder names no exception on the wire, so every refusal of
    /// one of this service's modelled exceptions must carry none of them.
    fn error_code(&self) -> &str {
        ["__type", "code", "Code"]
            .iter()
            .find_map(|member| self.body[*member].as_str())
            .unwrap_or_default()
    }

    /// How many `entities` the answer carries, or `None` when it carries no list at all.
    fn entity_count(&self) -> Option<usize> {
        self.body["entities"].as_array().map(Vec::len)
    }

    /// The `nextToken` the answer carries, if any.
    fn next_token(&self) -> Option<String> {
        self.body["nextToken"].as_str().map(str::to_string)
    }

    /// The `message` the answer carries, or the empty string when it carries none.
    fn message(&self) -> &str {
        self.body["message"].as_str().unwrap_or_default()
    }
}

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "amplifyuibuilder.eu-west-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_AMPLIFYUIBUILDER);
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// The create payload of each entity kind: the members its `Create*Data` requires, which is
/// all a case about page tokens needs.
fn minimal_component(name: &str) -> Value {
    json!({
        "name": name,
        "componentType": "View",
        "properties": {},
        "variants": [],
        "overrides": {},
        "bindingProperties": {},
    })
}

fn minimal_form(name: &str) -> Value {
    json!({
        "name": name,
        "formActionType": "create",
        "dataType": {"dataSourceType": "DataStore", "dataTypeName": "Post"},
        "fields": {},
        "style": {},
        "sectionalElements": {},
        "schemaVersion": "1.0",
    })
}

fn minimal_theme(name: &str) -> Value {
    json!({"name": name, "values": []})
}

/// A codegen job carries no name: `StartCodegenJobData` requires only `renderConfig`, a
/// union, so the smallest payload names one of its variants.
fn minimal_codegen_job() -> Value {
    json!({"renderConfig": {"react": {}}})
}

/// Where an entity kind of this app environment is created and listed.
fn collection_uri(kind: &str) -> String {
    format!("/app/{APP_ID}/environment/{ENVIRONMENT}/{kind}")
}

/// Where an entity kind of this app environment is exported: the `@http` URI the `Export*`
/// operations are bound to.
fn export_uri(kind: &str) -> String {
    format!("/export/app/{APP_ID}/environment/{ENVIRONMENT}/{kind}")
}

/// Create one entity of `kind` and insist the service stored it: every case here needs a
/// store that has handed out cursors.
async fn create(router: &MultiServiceRouter, kind: &str, data: Value) {
    let created = call(router, "POST", &collection_uri(kind), Some(data)).await;
    assert_eq!(
        created.status, 200,
        "case create {kind}: creating the fixture must answer HTTP 200, got {} with {:?}",
        created.status, created.body
    );
}

/// The four collections this service pages, each named by the last segment of the `@http`
/// URI its operations are bound to.
const COLLECTIONS: [&str; 4] = ["components", "forms", "themes", "codegen-jobs"];

/// How many records of each collection the fixture creates: enough that the cursors the
/// store has handed out cover every cursor the rows below spell, letter digits included.
const RECORDS_PER_COLLECTION: usize = 4;

/// The operations a page token can be presented to, each with the `@http` URI it is bound
/// to and the collection whose issued tokens it honours — a token names a page of ONE
/// collection, so each row is driven with a token of the collection it pages.
struct Paginated {
    operation: &'static str,
    uri: String,
    collection: &'static str,
}

/// The crate's operation contract, rendered from this service's Smithy model: the source of
/// which operations carry `@paginated`. Embedded at compile time so the set the table below
/// is checked against is derived from the contract rather than copied out of it.
const OPERATION_CONTRACT: &str = include_str!("../../OPERATIONS.md");

/// Every operation the contract marks `@paginated`, in the order it lists them: the
/// operation of each `## <Operation>` heading whose `- **Traits:**` line carries that trait.
/// Checked against the table below, so a paginated operation added to the model — or a row
/// dropped from the table — fails here instead of leaving the claim that every one of them
/// is driven unchecked.
fn paginated_in_the_contract() -> Vec<&'static str> {
    let mut operation: Option<&'static str> = None;
    let mut paginated: Vec<&'static str> = Vec::new();
    for line in OPERATION_CONTRACT.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            operation = Some(heading.trim());
        }
        if line.starts_with("- **Traits:**") && line.contains("@paginated") {
            paginated.push(operation.unwrap_or_else(|| {
                panic!("the contract must name an operation before its traits: {line:?}")
            }));
        }
    }
    assert!(
        !paginated.is_empty(),
        "the operation contract must mark at least one operation @paginated, got none in {} bytes",
        OPERATION_CONTRACT.len()
    );
    paginated
}

fn paginated_operations() -> Vec<Paginated> {
    vec![
        Paginated {
            operation: "ListComponents",
            uri: collection_uri("components"),
            collection: "components",
        },
        Paginated {
            operation: "ExportComponents",
            uri: export_uri("components"),
            collection: "components",
        },
        Paginated {
            operation: "ListForms",
            uri: collection_uri("forms"),
            collection: "forms",
        },
        Paginated {
            operation: "ExportForms",
            uri: export_uri("forms"),
            collection: "forms",
        },
        Paginated {
            operation: "ListThemes",
            uri: collection_uri("themes"),
            collection: "themes",
        },
        Paginated {
            operation: "ExportThemes",
            uri: export_uri("themes"),
            collection: "themes",
        },
        Paginated {
            operation: "ListCodegenJobs",
            uri: collection_uri("codegen-jobs"),
            collection: "codegen-jobs",
        },
    ]
}

/// The digits of a token: everything after the literal prefix.
fn digits_of(token: &str) -> &str {
    token
        .strip_prefix(TOKEN_PREFIX)
        .unwrap_or_else(|| panic!("the token {token:?} must start with {TOKEN_PREFIX:?}"))
}

/// A token spelled exactly as the service spells one — same prefix, same digest as `issued`
/// — carrying `cursor`.
fn mint(issued: &str, cursor: u64) -> String {
    let scope = &digits_of(issued)[..SCOPE_HEX_WIDTH];
    format!("{TOKEN_PREFIX}{scope}{cursor:0width$x}", width = CURSOR_HEX_WIDTH)
}

/// The cursor the token `issued` carries.
fn cursor_of(issued: &str) -> u64 {
    let digits = &issued[issued.len() - CURSOR_HEX_WIDTH..];
    u64::from_str_radix(digits, 16).unwrap_or_else(|error| {
        panic!("the token {issued:?} must end in {CURSOR_HEX_WIDTH} hex digits: {error}")
    })
}

/// Walk the list of `collection` one record at a time, returning every token it issued:
/// each one is a token the service really handed out over that collection.
async fn issued_tokens(
    router: &MultiServiceRouter,
    collection: &str,
    pages_at_most: usize,
) -> Vec<String> {
    let list_uri = collection_uri(collection);
    let mut tokens: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let uri = match &token {
            Some(token) => format!("{list_uri}?maxResults=1&nextToken={token}"),
            None => format!("{list_uri}?maxResults=1"),
        };
        let page = call(router, "GET", &uri, None).await;
        assert_eq!(
            page.status, 200,
            "case {collection} nextToken={token:?}: a token the list issued must be served, got \
             {} with {:?}",
            page.status, page.body
        );
        match page.next_token() {
            Some(next) => {
                tokens.push(next.clone());
                token = Some(next);
            }
            None => break,
        }
        assert!(
            tokens.len() < pages_at_most,
            "walking the {collection} one at a time must issue fewer than {pages_at_most} tokens, \
             got {tokens:?}"
        );
    }
    tokens
}

/// The last token a one-record-at-a-time walk of `collection` issued: a token of that
/// collection the service really handed out, which is the digest a row driving an operation
/// that pages it mints its cursors under.
async fn fixture_token(router: &MultiServiceRouter, collection: &str) -> String {
    issued_tokens(router, collection, RECORDS_PER_COLLECTION)
        .await
        .last()
        .unwrap_or_else(|| {
            panic!("a walk of the {collection} one at a time must issue at least one token")
        })
        .clone()
}

/// Create the fixture: `RECORDS_PER_COLLECTION` records of every collection this service
/// pages, each collection's records created together.
async fn fill(router: &MultiServiceRouter) {
    for index in 0..RECORDS_PER_COLLECTION {
        create(
            router,
            "components",
            minimal_component(&format!("Component-{index}")),
        )
        .await;
    }
    for index in 0..RECORDS_PER_COLLECTION {
        create(router, "forms", minimal_form(&format!("Form-{index}"))).await;
    }
    for index in 0..RECORDS_PER_COLLECTION {
        create(router, "themes", minimal_theme(&format!("Theme-{index}"))).await;
    }
    for _ in 0..RECORDS_PER_COLLECTION {
        create(router, "codegen-jobs", minimal_codegen_job()).await;
    }
}

/// A re-spelling of a minted token: how the case rewrites it, prefix and digits included.
struct Spelling {
    case: &'static str,
    respell: fn(&str) -> String,
}

fn as_minted(token: &str) -> String {
    token.to_string()
}

fn upper_case_every_digit(token: &str) -> String {
    format!("{TOKEN_PREFIX}{}", digits_of(token).to_ascii_uppercase())
}

fn upper_case_cursor_half(token: &str) -> String {
    let (scope, cursor) = digits_of(token).split_at(SCOPE_HEX_WIDTH);
    format!("{TOKEN_PREFIX}{scope}{}", cursor.to_ascii_uppercase())
}

fn upper_case_scope_half(token: &str) -> String {
    let (scope, cursor) = digits_of(token).split_at(SCOPE_HEX_WIDTH);
    format!("{TOKEN_PREFIX}{}{cursor}", scope.to_ascii_uppercase())
}

/// The first letter digit upper-cased and no other character touched: the smallest
/// difference from the minted spelling there is. A token whose digits are all `0`-`9` has
/// none, and is returned unchanged — it IS the minted spelling.
fn upper_case_one_digit(token: &str) -> String {
    let mut digits = digits_of(token).as_bytes().to_vec();
    if let Some(at) = digits.iter().position(u8::is_ascii_lowercase) {
        digits[at] = digits[at].to_ascii_uppercase();
    }
    format!(
        "{TOKEN_PREFIX}{}",
        String::from_utf8(digits).expect("upper-casing an ASCII digit leaves it ASCII")
    )
}

fn upper_case_the_prefix(token: &str) -> String {
    format!(
        "{}{}",
        TOKEN_PREFIX.to_ascii_uppercase(),
        digits_of(token)
    )
}

fn spellings() -> Vec<Spelling> {
    vec![
        Spelling {
            case: "as minted",
            respell: as_minted,
        },
        Spelling {
            case: "every digit upper-cased",
            respell: upper_case_every_digit,
        },
        Spelling {
            case: "the cursor half upper-cased",
            respell: upper_case_cursor_half,
        },
        Spelling {
            case: "the scope half upper-cased",
            respell: upper_case_scope_half,
        },
        Spelling {
            case: "one digit upper-cased",
            respell: upper_case_one_digit,
        },
        Spelling {
            case: "the prefix upper-cased",
            respell: upper_case_the_prefix,
        },
    ]
}

/// Only the spelling this service mints is honoured: every paginated operation serves the
/// minted token and refuses every other spelling of the same position.
///
/// The cursors the rows carry are chosen for how hex renders them: below ten a cursor's
/// digits are all `0`-`9`, so no re-spelling of it can differ from the minted one, while
/// from ten upwards it carries the letter digits `a`-`f` an upper-casing changes.
#[tokio::test]
async fn only_the_minted_spelling_of_a_page_token_is_honoured_by_every_paginated_operation() {
    let router = emulator();
    let mut driven: Vec<&str> = paginated_operations()
        .iter()
        .map(|row| row.operation)
        .collect();
    let mut in_the_contract = paginated_in_the_contract();
    driven.sort_unstable();
    in_the_contract.sort_unstable();
    assert_eq!(
        driven, in_the_contract,
        "case the table: every operation the contract marks @paginated must have a row, and no \
         row may name one it does not; driven {driven:?}, @paginated in the contract \
         {in_the_contract:?}"
    );

    fill(&router).await;

    // One token each collection's list really issued, so every row is minted under the
    // digest of the collection its operation pages.
    let mut fixture_tokens: Vec<(&str, String)> = Vec::new();
    for collection in COLLECTIONS {
        fixture_tokens.push((collection, fixture_token(&router, collection).await));
    }
    let token_of = |collection: &str| -> String {
        fixture_tokens
            .iter()
            .find(|(named, _)| *named == collection)
            .map(|(_, token)| token.clone())
            .unwrap_or_else(|| panic!("no fixture token for the {other} collection", other = collection))
    };

    // The highest cursor the store has handed out: the codegen jobs were created last, so a
    // token of their list carries it. Every cursor the rows spell must sit inside the span
    // the store handed out, or the row would be refused for its cursor rather than for its
    // spelling.
    let highest = cursor_of(&token_of("codegen-jobs"));
    let cursors: Vec<(&str, u64)> = vec![
        ("the first cursor handed out, no letter digit", 1),
        ("the lowest cursor with a letter digit", 10),
        ("a cursor whose letter digit is b", 11),
        ("a cursor whose letter digit is f", 15),
    ];
    for (case, cursor) in &cursors {
        assert!(
            *cursor <= highest,
            "case {case} (cursor {cursor}): the fixture must hand out at least this cursor, \
             highest handed out {highest}"
        );
    }

    let mut respellings_that_differ = 0_usize;
    for Paginated {
        operation,
        uri,
        collection,
    } in paginated_operations()
    {
        let digest_source = token_of(collection);
        for (cursor_case, cursor) in &cursors {
            let minted = mint(&digest_source, *cursor);
            for Spelling { case, respell } in spellings() {
                let token = respell(&minted);
                let answer = call(&router, "GET", &format!("{uri}?nextToken={token}"), None).await;
                if token == minted {
                    assert_eq!(
                        answer.status, 200,
                        "case {operation} / {cursor_case} / {case} ({token:?}): the token this \
                         service mints must be served, got {} with {:?}",
                        answer.status, answer.body
                    );
                    assert!(
                        answer.entity_count().is_some(),
                        "case {operation} / {cursor_case} / {case} ({token:?}): a served page \
                         must carry an entities list, got {:?}",
                        answer.body
                    );
                    if *cursor == 1 {
                        assert_eq!(
                            answer.entity_count(),
                            Some(RECORDS_PER_COLLECTION),
                            "case {operation} / {cursor_case} / {case} ({token:?}): a page \
                             resumed at the head must carry every record of the {collection}, \
                             got {:?}",
                            answer.body
                        );
                    }
                } else {
                    respellings_that_differ += 1;
                    assert_eq!(
                        answer.status, 400,
                        "case {operation} / {cursor_case} / {case} ({token:?}): a spelling this \
                         service never mints must be refused, got {} with {:?}",
                        answer.status, answer.body
                    );
                    assert_eq!(
                        answer.entity_count(),
                        None,
                        "case {operation} / {cursor_case} / {case} ({token:?}): a refusal must \
                         carry no entities, got {:?}",
                        answer.body
                    );
                    assert_eq!(
                        answer.error_code(),
                        "",
                        "case {operation} / {cursor_case} / {case} ({token:?}): a refusal must \
                         name no error type, got {:?}",
                        answer.body
                    );
                    let message = answer.message();
                    assert!(
                        message.contains(operation) && message.contains(&token),
                        "case {operation} / {cursor_case} / {case} ({token:?}): the refusal must \
                         name the operation and the token it refuses, got {message:?}"
                    );
                }
            }
        }
    }
    assert!(
        respellings_that_differ > 0,
        "the cases must present at least one spelling that differs from the minted token, \
         presented {respellings_that_differ}"
    );

    // Refusing those spellings changes nothing for a caller walking the tokens the service
    // issued: every one of them is still served as a page.
    for collection in COLLECTIONS {
        for token in issued_tokens(&router, collection, RECORDS_PER_COLLECTION).await {
            let answer = call(
                &router,
                "GET",
                &format!("{}?maxResults=1&nextToken={token}", collection_uri(collection)),
                None,
            )
            .await;
            assert_eq!(
                answer.status, 200,
                "case issued {collection} token {token:?}: a token the service handed out must \
                 still be served, got {} with {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.entity_count(),
                Some(1),
                "case issued {collection} token {token:?}: a page of maxResults=1 must carry one \
                 entity, got {:?}",
                answer.body
            );
        }
    }
}

/// The spelling the service mints is lower-case hex throughout: every token every paginated
/// list of this service issues carries the literal prefix and then exactly the digits `0`-`9`
/// and `a`-`f`, which is what makes an upper-case digit a spelling no caller can have been
/// handed.
#[tokio::test]
async fn every_token_this_service_issues_is_spelled_in_lower_case_hex() {
    let router = emulator();
    fill(&router).await;

    let mut seen = 0_usize;
    for collection in COLLECTIONS {
        for token in issued_tokens(&router, collection, RECORDS_PER_COLLECTION).await {
            seen += 1;
            assert_eq!(
                token.len(),
                TOKEN_PREFIX.len() + SCOPE_HEX_WIDTH + CURSOR_HEX_WIDTH,
                "case {collection} token {token:?}: a token must be the prefix, the scope digest \
                 and the cursor"
            );
            let digits = digits_of(&token);
            let unmintable: Vec<char> = digits
                .chars()
                .filter(|digit| !digit.is_ascii_digit() && !('a'..='f').contains(digit))
                .collect();
            assert!(
                unmintable.is_empty(),
                "case {collection} token {token:?}: every digit must be a lower-case hex digit, \
                 got {unmintable:?}"
            );
        }
    }
    assert!(
        seen >= COLLECTIONS.len(),
        "every collection's walk must issue at least one token, got {seen} over {} collections",
        COLLECTIONS.len()
    );
}
