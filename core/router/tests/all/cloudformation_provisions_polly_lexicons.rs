// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares an `AWS::Polly::Lexicon` deploys: the PLS document is
//! stored in Amazon Polly's own lexicon store under the name the template states, the stack
//! publishes the lexicon's ARN through `Ref`, `Fn::GetAtt Id` and `DescribeStackResources` —
//! the very handle that service reports for the lexicon — a re-declared document reaches the
//! stored lexicon, deleting the stack takes it away, and a document Amazon Polly REFUSES fails
//! the resource with that service's own refusal and rolls the stack back.
//!
//! The rule under test: **a resource type Amazon Web Services publishes is one a template may
//! declare, and a declaration of it is deployed by calling the service that OWNS the type — so
//! what the stack publishes is a handle that service resolves, and what that service refuses is
//! a FAILED RESOURCE rather than a template-format error.** Two crates have to agree for that
//! to hold (CloudFormation submits the template and makes the call, Amazon Polly serves it), so
//! the suite lives here: a crate-local test can only ever see one side of it.
//!
//! The rows of the deploy table differ along what the rule generalises over: the lexicon NAME
//! (the shortest the modelled `^[0-9A-Za-z]{1,20}$` admits, a mixed-case one, one that is all
//! digits, one of the full 20 characters), the document (two of the phonetic alphabets that
//! service supports, two languages, one and three lexemes), which published return value the
//! output reads (`Ref`, `Fn::GetAtt Id`), the template spelling (JSON with long-form
//! intrinsics, YAML with the short-form tags) and the Region the stack is deployed in.
//!
//! The refusal rows differ along the CLASS of document Amazon Polly refuses: one that is not a
//! PLS lexicon at all, one declaring a phonetic alphabet it does not support, one whose
//! `xml:lang` names no language it speaks, and one whose lexeme replacement passes the
//! published per-lexeme quota. Each is that service's own refusal, reported on the resource
//! that failed — never the `Template format error: Unrecognized resource types` a type
//! CloudFormation does not know is refused with, which no row of either table may ever see.
//!
//! The stack's own transitions are driven through the store's clock
//! ([`crate::cloudformation_stack_clock::settle_the_stacks`]) rather than waited for, so no row
//! here races the host.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_stack_clock::settle_the_stacks;
use crate::query_wire::{elements, form_encode, opt_element, outputs_of, path_encode,
    physical_ids_of};

/// The resource type under test, as a template declares it.
const POLLY_LEXICON: &str = "AWS::Polly::Lexicon";

/// The logical id every template below gives its lexicon, so each physical id is read off the
/// resource it belongs to.
const LEXICON_LOGICAL_ID: &str = "Lex";

/// The output keys every template publishes: the lexicon's `Ref` and the `Id` its one
/// `Fn::GetAtt` reads.
const REF_OUTPUT: &str = "LexiconRef";
const ID_OUTPUT: &str = "LexiconId";

/// The refusal a type CloudFormation does not know is answered with, which no row here may
/// ever see: the whole point of the rule is that a published type is not a template-format
/// error.
const UNRECOGNIZED_TYPES: &str = "Unrecognized resource types";

/// The error code Amazon Polly answers for a lexicon it does not hold, which is what a read of
/// a lexicon a failed or deleted stack left nothing of must carry.
const LEXICON_NOT_FOUND: &str = "LexiconNotFoundException";

/// The `HandlerErrorCode` class a provider puts a refusal of the REQUEST in, which is the class
/// every refusal below falls in.
const HANDLER_ERROR_INVALID_REQUEST: &str = "InvalidRequest";

/// The account id this emulator mints, which every ARN it builds carries.
const ACCOUNT: &str = "000000000000";

/// The ARN Amazon Polly reports for the lexicon `name` of `region`
/// (`LexiconAttributes$LexiconArn`), which is the identity this type's `Ref` and `Id` carry.
fn lexicon_arn(region: &str, name: &str) -> String {
    format!("arn:aws:polly:{region}:{ACCOUNT}:lexicon/{name}")
}

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them, with the engine the stack clock is driven through.
fn build_router_and_engine() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_polly_parrot_v1::EmulatedService::new(Arc::clone(&engine)),
    );
    (router, engine)
}

/// A SigV4 `Authorization` header whose credential scope names `service` in `region`, which is
/// what routes the request and what each handler reads its Region from. The signature is never
/// checked: this router runs with request authentication off.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation action over its awsQuery wire, signed for `region`.
async fn cloudformation(
    router: &MultiServiceRouter,
    region: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{region}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation", region))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// `GetLexicon` over Amazon Polly's own restJson1 wire (`GET /v1/lexicons/{Name}`), which is
/// the read a client of that service makes for the lexicon a stack published.
async fn get_lexicon(router: &MultiServiceRouter, region: &str, name: &str) -> (u16, Value) {
    let request = http::Request::builder()
        .method("GET")
        .uri(format!("/v1/lexicons/{}", path_encode(name)))
        .header("host", format!("polly.{region}.amazonaws.com"))
        .header("authorization", authorization("polly", region))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, payload)
}

/// The modelled error code a restJson1 answer carries (`__type`), without the namespace it may
/// be qualified with.
fn error_code(payload: &Value) -> String {
    payload
        .get("__type")
        .and_then(Value::as_str)
        .map(|code| code.rsplit(['#', ':']).next().unwrap_or(code).to_string())
        .unwrap_or_default()
}

/// A PLS 1.0 lexicon declaring `alphabet` for `language` and carrying `lexemes` lexemes, as one
/// line — the form a YAML single-quoted scalar and a JSON string both carry unchanged.
///
/// Source: PLS 1.0 (the W3C Pronunciation Lexicon Specification), whose `lexicon` document
/// element declares the namespace, the version, the alphabet and the language, with `lexeme`,
/// `grapheme` and `alias` inside it — the vocabulary Amazon Polly's own lexicon documentation
/// uses.
fn pls(alphabet: &str, language: &str, lexemes: usize) -> String {
    let body: String = (0..lexemes)
        .map(|index| {
            format!("<lexeme><grapheme>G{index}</grapheme><alias>Grapheme {index}</alias></lexeme>")
        })
        .collect();
    format!(
        "<lexicon version=\"1.0\" \
         xmlns=\"http://www.w3.org/2005/01/pronunciation-lexicon\" \
         alphabet=\"{alphabet}\" xml:lang=\"{language}\">{body}</lexicon>"
    )
}

/// One row of the deploy table: a stack declaring one lexicon, and what Amazon Polly must then
/// hold for it.
struct Row {
    case: &'static str,
    /// The Region the row deploys in, which is the Region the lexicon is stored in: a lexicon
    /// is a regional resource of that service.
    region: &'static str,
    /// The name the declaration states, which is the resource's physical id and the handle
    /// every Amazon Polly call on the lexicon takes.
    name: &'static str,
    /// The phonetic alphabet and the language the document declares, which that service derives
    /// the lexicon's reported attributes from.
    alphabet: &'static str,
    language: &'static str,
    /// How many lexemes the document carries, which is the `LexemesCount` it reports.
    lexemes: usize,
    /// The template body, built from the row's own values.
    template: fn(&Row) -> String,
}

/// The JSON spelling of a row's template, with long-form intrinsics in its outputs.
fn json_template(row: &Row) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "one Amazon Polly pronunciation lexicon",
        "Resources": {
            LEXICON_LOGICAL_ID: {
                "Type": POLLY_LEXICON,
                "Properties": {
                    "Name": row.name,
                    "Content": pls(row.alphabet, row.language, row.lexemes),
                },
            },
        },
        "Outputs": {
            REF_OUTPUT: { "Value": { "Ref": LEXICON_LOGICAL_ID } },
            ID_OUTPUT: { "Value": { "Fn::GetAtt": [LEXICON_LOGICAL_ID, "Id"] } },
        },
    })
    .to_string()
}

/// The YAML spelling of the same template, with the short-form intrinsic tags and the document
/// in a single-quoted scalar — which carries the `"` of every XML attribute literally.
fn yaml_template(row: &Row) -> String {
    format!(
        "\
Resources:
  {LEXICON_LOGICAL_ID}:
    Type: {POLLY_LEXICON}
    Properties:
      Name: {name}
      Content: '{content}'
Outputs:
  {REF_OUTPUT}:
    Value: !Ref {LEXICON_LOGICAL_ID}
  {ID_OUTPUT}:
    Value: !GetAtt {LEXICON_LOGICAL_ID}.Id
",
        name = row.name,
        content = pls(row.alphabet, row.language, row.lexemes),
    )
}

fn rows() -> Vec<Row> {
    vec![
        // The issue's own stack: one lexicon with both published return values read back, in
        // JSON with long-form intrinsics.
        Row {
            case: "a mixed-case name, ipa for en-US, one lexeme, JSON spelling",
            region: "us-east-1",
            name: "SimToReal",
            alphabet: "ipa",
            language: "en-US",
            lexemes: 1,
            template: json_template,
        },
        // Another alphabet that service supports, another language, three lexemes, and the
        // SHORTEST name the modelled pattern admits — in YAML with the short-form tags.
        Row {
            case: "a one-character name, x-sampa for de-DE, three lexemes, YAML spelling",
            region: "eu-west-1",
            name: "L",
            alphabet: "x-sampa",
            language: "de-DE",
            lexemes: 3,
            template: yaml_template,
        },
        // A name that is all DIGITS, which the pattern admits as readily as letters, in another
        // Region again.
        Row {
            case: "an all-digit name, ipa for en-GB, two lexemes",
            region: "us-west-2",
            name: "20260109",
            alphabet: "ipa",
            language: "en-GB",
            lexemes: 2,
            template: json_template,
        },
        // The LONGEST name the pattern admits: 20 characters.
        Row {
            case: "a name of the full 20 characters the pattern admits",
            region: "ap-southeast-2",
            name: "AbcdefghijKlmnopqrst",
            alphabet: "ipa",
            language: "ja-JP",
            lexemes: 1,
            template: yaml_template,
        },
    ]
}

/// Submit a template, drive the stack's clock past the transition the create owes, and answer
/// the `DescribeStacks` body.
async fn create_and_settle(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    region: &str,
    stack_name: &str,
    template: &str,
    settles: usize,
) -> String {
    let (status, body) = cloudformation(
        router,
        region,
        "CreateStack",
        &[("StackName", stack_name), ("TemplateBody", template)],
    )
    .await;
    assert!(
        !body.contains(UNRECOGNIZED_TYPES),
        "case {case:?}: expected {POLLY_LEXICON} to be a type a template may declare, got {body}"
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );
    for _ in 0..settles {
        settle_the_stacks(router, engine, case).await;
    }
    let (status, described) =
        cloudformation(router, region, "DescribeStacks", &[("StackName", stack_name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with body {described}"
    );
    described
}

#[tokio::test]
async fn a_deployed_stack_stores_the_lexicon_amazon_polly_serves() {
    for (index, row) in rows().into_iter().enumerate() {
        let (router, engine) = build_router_and_engine();
        let case = row.case;
        let stack_name = format!("polly-lexicon-stack-{index}");
        let template = (row.template)(&row);
        let described = create_and_settle(
            &router,
            &engine,
            case,
            row.region,
            &stack_name,
            &template,
            1,
        )
        .await;
        assert_eq!(
            opt_element(&described, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {case:?}: expected the create to complete, got {described}"
        );

        // Both published return values are the lexicon's ARN, which is the handle Amazon Polly
        // reports the lexicon under.
        let arn = lexicon_arn(row.region, row.name);
        let outputs = outputs_of(&described);
        for key in [REF_OUTPUT, ID_OUTPUT] {
            assert_eq!(
                outputs.get(key).map(String::as_str),
                Some(arn.as_str()),
                "case {case:?}: expected the {key} output to be {arn:?}, got {outputs:?}"
            );
        }
        let (_, resources) = cloudformation(
            &router,
            row.region,
            "DescribeStackResources",
            &[("StackName", &stack_name)],
        )
        .await;
        let physical = physical_ids_of(&resources);
        assert_eq!(
            physical.get(LEXICON_LOGICAL_ID).map(String::as_str),
            Some(arn.as_str()),
            "case {case:?}: expected the resource's physical id to be {arn:?}, got {physical:?}"
        );

        // The lexicon really is in Amazon Polly, stored verbatim under that name, with the
        // attributes that service derives from the document the template declared.
        let expected = pls(row.alphabet, row.language, row.lexemes);
        let (status, read) = get_lexicon(&router, row.region, row.name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected Amazon Polly to serve the published lexicon, got {status} \
             with body {read}"
        );
        let reported = (
            read.pointer("/Lexicon/Name").and_then(Value::as_str),
            read.pointer("/Lexicon/Content").and_then(Value::as_str),
            read.pointer("/LexiconAttributes/Alphabet")
                .and_then(Value::as_str),
            read.pointer("/LexiconAttributes/LanguageCode")
                .and_then(Value::as_str),
            read.pointer("/LexiconAttributes/LexemesCount")
                .and_then(Value::as_u64),
            read.pointer("/LexiconAttributes/LexiconArn")
                .and_then(Value::as_str),
        );
        assert_eq!(
            reported,
            (
                Some(row.name),
                Some(expected.as_str()),
                Some(row.alphabet),
                Some(row.language),
                Some(row.lexemes as u64),
                Some(arn.as_str()),
            ),
            "case {case:?}: expected the declared document stored under {:?}, reported under the \
             ARN the stack published, got {read}",
            row.name
        );

        // And it is stored in the Region the stack was deployed in alone: a lexicon is a
        // regional resource, so no other Region's read resolves the name.
        let elsewhere = if row.region == "us-east-1" {
            "eu-central-1"
        } else {
            "us-east-1"
        };
        let (status, read) = get_lexicon(&router, elsewhere, row.name).await;
        assert_eq!(
            (status, error_code(&read).as_str()),
            (404, LEXICON_NOT_FOUND),
            "case {case:?}: expected no lexicon in {elsewhere}, got {status} with body {read}"
        );
    }
}

#[tokio::test]
async fn a_re_declared_document_reaches_the_lexicon_amazon_polly_holds() {
    let (router, engine) = build_router_and_engine();
    let region = "us-east-1";
    let name = "UpdatedLexicon";
    let stack_name = "polly-lexicon-updated";
    let row = Row {
        case: "the first deployment",
        region,
        name,
        alphabet: "ipa",
        language: "en-US",
        lexemes: 1,
        template: json_template,
    };
    let described = create_and_settle(
        &router,
        &engine,
        row.case,
        region,
        stack_name,
        &json_template(&row),
        1,
    )
    .await;
    assert_eq!(
        opt_element(&described, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case \"the first deployment\": expected the create to complete, got {described}"
    );

    // The rows differ along what the re-declaration changes about the document: how many
    // lexemes it carries, its phonetic alphabet, and its language.
    let rows: [(&str, &str, &str, usize); 3] = [
        ("more lexemes in the same alphabet", "ipa", "en-US", 4),
        ("another phonetic alphabet", "x-sampa", "en-US", 2),
        ("another language", "ipa", "de-DE", 1),
    ];
    for (case, alphabet, language, lexemes) in rows {
        let content = pls(alphabet, language, lexemes);
        let template = json!({
            "Resources": {
                LEXICON_LOGICAL_ID: {
                    "Type": POLLY_LEXICON,
                    "Properties": { "Name": name, "Content": content },
                },
            },
            "Outputs": {
                REF_OUTPUT: { "Value": { "Ref": LEXICON_LOGICAL_ID } },
                ID_OUTPUT: { "Value": { "Fn::GetAtt": [LEXICON_LOGICAL_ID, "Id"] } },
            },
        })
        .to_string();
        let (status, body) = cloudformation(
            &router,
            region,
            "UpdateStack",
            &[("StackName", stack_name), ("TemplateBody", &template)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from UpdateStack, got {status} with body {body}"
        );
        settle_the_stacks(&router, &engine, case).await;

        let (_, described) =
            cloudformation(&router, region, "DescribeStacks", &[("StackName", stack_name)]).await;
        assert_eq!(
            opt_element(&described, "StackStatus").as_deref(),
            Some("UPDATE_COMPLETE"),
            "case {case:?}: expected the update to complete, got {described}"
        );
        assert_eq!(
            outputs_of(&described).get(REF_OUTPUT).map(String::as_str),
            Some(lexicon_arn(region, name).as_str()),
            "case {case:?}: expected the lexicon to keep the identity it was stored under, got \
             {described}"
        );

        // The change reached the lexicon THAT service holds, replacing the document in place
        // rather than leaving the one the create stored.
        let (status, read) = get_lexicon(&router, region, name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected Amazon Polly to still serve the lexicon, got {status} with \
             body {read}"
        );
        let reported = (
            read.pointer("/Lexicon/Content").and_then(Value::as_str),
            read.pointer("/LexiconAttributes/Alphabet")
                .and_then(Value::as_str),
            read.pointer("/LexiconAttributes/LanguageCode")
                .and_then(Value::as_str),
            read.pointer("/LexiconAttributes/LexemesCount")
                .and_then(Value::as_u64),
        );
        assert_eq!(
            reported,
            (
                Some(content.as_str()),
                Some(alphabet),
                Some(language),
                Some(lexemes as u64),
            ),
            "case {case:?}: expected the re-declared document to be the one stored, got {read}"
        );
    }
}

#[tokio::test]
async fn deleting_the_stack_deletes_the_lexicon_it_stored() {
    let (router, engine) = build_router_and_engine();
    let region = "us-east-1";
    let case = "two lexicons deleted with their stack";
    let stack_name = "polly-lexicon-deleted";
    let names = ["FirstLexicon", "SecondLexicon"];
    let documents = [pls("ipa", "en-US", 1), pls("x-sampa", "fr-FR", 2)];
    let template = json!({
        "Resources": {
            "First": {
                "Type": POLLY_LEXICON,
                "Properties": { "Name": names[0], "Content": documents[0] },
            },
            "Second": {
                "Type": POLLY_LEXICON,
                "Properties": { "Name": names[1], "Content": documents[1] },
            },
        },
        "Outputs": {
            "FirstRef": { "Value": { "Ref": "First" } },
            "SecondRef": { "Value": { "Fn::GetAtt": ["Second", "Id"] } },
        },
    })
    .to_string();

    let described =
        create_and_settle(&router, &engine, case, region, stack_name, &template, 1).await;
    assert_eq!(
        opt_element(&described, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: expected the create to complete, got {described}"
    );
    for name in names {
        let (status, read) = get_lexicon(&router, region, name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected Amazon Polly to hold {name}, got {status} with body {read}"
        );
    }

    let (status, body) =
        cloudformation(&router, region, "DeleteStack", &[("StackName", stack_name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {body}"
    );
    settle_the_stacks(&router, &engine, case).await;

    for name in names {
        let (status, read) = get_lexicon(&router, region, name).await;
        assert_eq!(
            (status, error_code(&read).as_str()),
            (404, LEXICON_NOT_FOUND),
            "case {case:?}: expected {name} to be gone from Amazon Polly, got {status} with body \
             {read}"
        );
    }
}

/// One refusal row: a document Amazon Polly will not store, and what the failed resource must
/// report for it.
struct Refused {
    case: &'static str,
    /// The name the declaration states, which no lexicon may be left behind under.
    name: &'static str,
    /// The `Content` the declaration states, which that service refuses.
    content: fn() -> String,
    /// The FIXED sentence Amazon Polly words that class of refusal with, which the resource's
    /// failure reason has to carry.
    sentence: &'static str,
    /// The error code that service answers, which the SDK diagnostic in the reason names.
    code: &'static str,
}

/// How long a replacement has to be to pass the published per-lexeme quota (100 characters for
/// a lexeme rule, from Amazon Polly's own published lexicon quotas).
const PAST_THE_LEXEME_QUOTA: usize = 101;

fn refusals() -> Vec<Refused> {
    vec![
        // The issue's own refusal: content that is not a PLS lexicon at all.
        Refused {
            case: "content that is not a PLS lexicon document",
            name: "NotALexicon",
            content: || "<notALexicon>nope</notALexicon>".to_string(),
            sentence: "Invalid PLS Lexicon",
            code: "InvalidLexiconException",
        },
        // A document element that declares no PLS version is not a PLS 1.0 lexicon either.
        Refused {
            case: "a lexicon element declaring no PLS version",
            name: "NoVersion",
            content: || {
                "<lexicon xmlns=\"http://www.w3.org/2005/01/pronunciation-lexicon\" \
                 alphabet=\"ipa\" xml:lang=\"en-US\"><lexeme><grapheme>G</grapheme>\
                 <alias>Grapheme</alias></lexeme></lexicon>"
                    .to_string()
            },
            sentence: "Invalid PLS Lexicon",
            code: "InvalidLexiconException",
        },
        // A phonetic alphabet that service does not support is refused as an invalid document.
        Refused {
            case: "a phonetic alphabet Amazon Polly does not support",
            name: "BadAlphabet",
            content: || pls("x-made-up", "en-US", 1),
            sentence: "Invalid PLS Lexicon",
            code: "InvalidLexiconException",
        },
        // An `xml:lang` naming no language that service speaks is its own refusal, with its own
        // code and sentence.
        Refused {
            case: "an xml:lang naming no language Amazon Polly speaks",
            name: "BadLanguage",
            content: || pls("ipa", "zz-ZZ", 1),
            sentence: "Unsupported PLS language",
            code: "UnsupportedPlsLanguageException",
        },
        // And a lexeme replacement past the published per-lexeme quota is a third class again.
        Refused {
            case: "a lexeme replacement past the published per-lexeme quota",
            name: "LongLexeme",
            content: || {
                format!(
                    "<lexicon version=\"1.0\" \
                     xmlns=\"http://www.w3.org/2005/01/pronunciation-lexicon\" \
                     alphabet=\"ipa\" xml:lang=\"en-US\"><lexeme><grapheme>G</grapheme>\
                     <alias>{}</alias></lexeme></lexicon>",
                    "a".repeat(PAST_THE_LEXEME_QUOTA)
                )
            },
            sentence: "Lexeme rule length has been exceeded",
            code: "MaxLexemeLengthExceededException",
        },
    ]
}

#[tokio::test]
async fn a_document_amazon_polly_refuses_rolls_the_stack_back() {
    let region = "us-east-1";
    for (index, row) in refusals().into_iter().enumerate() {
        let (router, engine) = build_router_and_engine();
        let case = row.case;
        let stack_name = format!("polly-lexicon-refusal-{index}");
        let template = json!({
            "Resources": {
                LEXICON_LOGICAL_ID: {
                    "Type": POLLY_LEXICON,
                    "Properties": { "Name": row.name, "Content": (row.content)() },
                },
            },
            "Outputs": { REF_OUTPUT: { "Value": { "Ref": LEXICON_LOGICAL_ID } } },
        })
        .to_string();

        // The create fails, so the stack owes its own conclusion and then the rollback that
        // conclusion makes due: two transitions on the stack's own clock.
        let described = create_and_settle(
            &router,
            &engine,
            case,
            region,
            &stack_name,
            &template,
            2,
        )
        .await;
        assert_eq!(
            opt_element(&described, "StackStatus").as_deref(),
            Some("ROLLBACK_COMPLETE"),
            "case {case:?}: expected the failed create to be rolled back rather than publish a \
             lexicon Amazon Polly never stored, got {described}"
        );

        // The failure is the OWNING service's own refusal, on the resource that failed, quoted
        // in the envelope every handler refusal is reported in — and never a refusal of the
        // template.
        let (_, events) = cloudformation(
            &router,
            region,
            "DescribeStackEvents",
            &[("StackName", &stack_name)],
        )
        .await;
        assert!(
            !events.contains(UNRECOGNIZED_TYPES),
            "case {case:?}: expected no template-format error for a type AWS publishes, got \
             {events}"
        );
        let reasons = elements(&events, "ResourceStatusReason");
        let envelope = format!(
            "(Service: Polly; Operation: PutLexicon; Status Code: 400; Error Code: {};",
            row.code
        );
        let suffix = format!("HandlerErrorCode: {HANDLER_ERROR_INVALID_REQUEST}");
        assert!(
            reasons.iter().any(|reason| reason.contains(row.sentence)
                && reason.contains(&envelope)
                && reason.contains(&suffix)),
            "case {case:?}: expected a failure reason carrying {:?}, {envelope:?} and \
             {suffix:?}, got {reasons:?}",
            row.sentence
        );

        // And nothing was stored: Amazon Polly holds no lexicon under the declared name.
        let (status, read) = get_lexicon(&router, region, row.name).await;
        assert_eq!(
            (status, error_code(&read).as_str()),
            (404, LEXICON_NOT_FOUND),
            "case {case:?}: expected no lexicon under {:?}, got {status} with body {read}",
            row.name
        );
    }
}
