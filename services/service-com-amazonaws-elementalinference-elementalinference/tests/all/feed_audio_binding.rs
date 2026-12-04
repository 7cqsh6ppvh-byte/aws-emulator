// SPDX-License-Identifier: CC0-1.0

//! Which other resource of this service each output of a feed is BOUND to, and which
//! AUDIO INPUT of the feed it reads from, end to end over the wire.
//!
//! Every case drives the real request path — the router picks the service from the SigV4
//! credential scope, the framework deserializes and validates the body, the handler runs,
//! and the response is serialized as `restJson1` — so what these tests assert is what a
//! client sees.
//!
//! THE FIRST RULE under test: an output config that names another resource of this service
//! is stored only when that reference RESOLVES in the Region the request was signed for,
//! so
//!
//! * a reference that resolves is stored and reported back by every later read of the
//!   feed, and the resource it names reports the feed under its own `references` list and
//!   the `REFERENCED` status that list decides;
//! * a reference that resolves to nothing is REFUSED with the modelled
//!   `ValidationException` (HTTP 400) and writes nothing — the same answer a dictionary or
//!   fixture reference that resolves to nothing earns;
//! * every operation that writes outputs into a feed applies it: `CreateFeed`,
//!   `UpdateFeed` and `AssociateFeed`.
//!
//! THE SECOND RULE under test: a feed exposes a set of audio inputs minted with it, every
//! output of the feed reads one of them, and the service REPORTS that binding — so
//!
//! * an output config that carries the binding (`CroppingConfig$audioInput`,
//!   `ClippingConfig$audioInput`, `SubtitlingConfig$audioInput`) comes back naming the
//!   input the output reads, on the answer of every operation that writes the output and
//!   on every later read, whether or not the request named one;
//! * an input the request DID name is kept rather than rewritten, so a read-modify-write
//!   round trip through `GetFeed` -> `UpdateFeed` (a full-replacement PUT) is a fixed
//!   point;
//! * a read of the feed reports the input set itself (`GetFeedResponse$inputs`), which is
//!   the set those bindings point into and the list the media data plane indexes by
//!   position (`/v1/feed/{id}/input/{n}/metadata`).
//!
//! Each rule is asserted over a TABLE whose rows differ along what it generalises over:
//! which kind of reference the config carries, which version of a question set it names,
//! which operation writes the output, the form of a value that resolves to no resource,
//! which output-config member carries the audio binding, whether the request stated it,
//! and how many outputs the feed holds.
//!
//! This file also DECLARES the suites for the resources the model update added, which
//! live under `tests/all/new_resources/`. The crate declares its suites by hand in
//! `tests/all.rs`, which a fix may not edit, and a file deeper than `tests/all/` is
//! declared by its own parent module rather than there — so the declarations are here,
//! beside the bindings those resources are reached through.

// `#[path]` on a module declared in `tests/all/feed_audio_binding.rs` resolves against
// that file's own directory, `tests/all/`, so each suite below is the file of the same
// name under `tests/all/new_resources/`.
#[path = "new_resources/lifecycles.rs"]
mod lifecycles;

use crate::harness::{
    call, create_function, create_question_set, custom_questions_config, function_output_config,
    output_config, poll_until, router, REGION, SIGNING_NAME,
};
use serde_json::{json, Value};
use service_com_amazonaws_elementalinference_elementalinference::state::{
    cannot_find_function_message, cannot_find_question_set_message,
    cannot_find_question_set_version_message, DEFAULT_AUDIO_INPUT_NAME,
};
use smithy_server_runtime::MultiServiceRouter;

/// One row of the binding table: how the output config is built, and where a read of the
/// feed finds the reference it carries.
struct Binding {
    /// What the case is about, named in every assertion.
    label: String,
    /// The `outputConfig` the write path sends.
    config: Value,
}

/// `POST /v1/feed` with one output named `output_name` carrying `config`.
async fn create_feed(
    router: &MultiServiceRouter,
    name: &str,
    output_name: &str,
    config: &Value,
) -> (u16, Value) {
    call(
        router,
        "POST",
        "/v1/feed",
        Some(json!({
            "name": name,
            "outputs": [{"name": output_name, "outputConfig": config, "status": "ENABLED"}]
        })),
    )
    .await
}

/// `PUT /v1/feed/{id}` replacing the feed's payload with one output carrying `config`.
async fn update_feed(
    router: &MultiServiceRouter,
    id: &str,
    output_name: &str,
    config: &Value,
) -> (u16, Value) {
    call(
        router,
        "PUT",
        &format!("/v1/feed/{id}"),
        Some(json!({
            "name": "bound-feed",
            "outputs": [{"name": output_name, "outputConfig": config, "status": "ENABLED"}]
        })),
    )
    .await
}

/// `POST /v1/feed/{id}/associate` appending one output carrying `config`.
async fn associate_feed(
    router: &MultiServiceRouter,
    id: &str,
    resource: &str,
    output_name: &str,
    config: &Value,
) -> (u16, Value) {
    call(
        router,
        "POST",
        &format!("/v1/feed/{id}/associate"),
        Some(json!({
            "associatedResourceName": resource,
            "outputs": [{"name": output_name, "outputConfig": config, "status": "ENABLED"}]
        })),
    )
    .await
}

/// `GET /v1/feed/{id}`, asserting it is served.
async fn get_feed(router: &MultiServiceRouter, id: &str, case: &str) -> Value {
    let (status, feed) = call(router, "GET", &format!("/v1/feed/{id}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetFeed answers 200, got {status} with {feed}"
    );
    feed
}

/// `GET /v1/feed/{id}`, looking again until the feed reports a SETTLED status.
///
/// A reconfiguration suspends the feed's status for the span of the work, and an append
/// runs on a settled feed, so a suite that appends after a PUT waits for the condition
/// rather than for a fixed time.
async fn settled_feed(router: &MultiServiceRouter, id: &str, case: &str) -> Value {
    poll_until(router, &format!("/v1/feed/{id}"), case, |status, feed| {
        status == 200 && feed["status"] != json!("UPDATING")
    })
    .await
    .1
}

/// The `outputConfig` of the output named `output_name` in `feed`.
fn stored_config(feed: &Value, output_name: &str, case: &str) -> Value {
    feed["outputs"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the feed reports its outputs, got {feed}"))
        .iter()
        .find(|output| output["name"] == json!(output_name))
        .map(|output| output["outputConfig"].clone())
        .unwrap_or_else(|| {
            panic!("case {case:?}: the feed holds an output named {output_name:?}, got {feed}")
        })
}

/// The bindings a feed's outputs can carry, each built over resources this endpoint really
/// holds: a function named by its ARN, a question set named at DRAFT, and the same set
/// named at the version published from it.
///
/// The rows span the kinds of reference the `OutputConfig` union admits and, for a question
/// set, both forms the modelled `QuestionSetVersion` takes (`^(DRAFT|[1-9][0-9]*)$`).
async fn bindings(router: &MultiServiceRouter) -> Vec<Binding> {
    let (_function_id, function_arn) = create_function(router, "bound-function").await;
    let question_set_id = create_question_set(router, "bound-question-set").await;
    let (status, published) = call(
        router,
        "POST",
        &format!("/v1/question-set/{question_set_id}/versions"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status, 200,
        "the question set publishes a version, got {status} with {published}"
    );
    let version = published["version"]
        .as_str()
        .unwrap_or_else(|| panic!("a published version reports its number, got {published}"))
        .to_string();

    vec![
        Binding {
            label: "a function output naming a held function".to_string(),
            config: function_output_config(&function_arn),
        },
        Binding {
            label: "custom questions naming the DRAFT version of a held question set"
                .to_string(),
            config: custom_questions_config(&question_set_id, "DRAFT"),
        },
        Binding {
            label: format!("custom questions naming published version {version}"),
            config: custom_questions_config(&question_set_id, &version),
        },
    ]
}

/// A reference that RESOLVES is stored and reported back, by every operation that writes
/// outputs into a feed.
#[tokio::test]
async fn a_resolving_reference_is_stored_by_every_write_path() {
    let router = router();
    for binding in bindings(&router).await {
        let case = binding.label.as_str();

        // CreateFeed stores it, and the create's own answer already reports it.
        let (status, created) = create_feed(&router, "bound-feed", "out1", &binding.config).await;
        assert_eq!(
            status, 202,
            "case {case:?}: CreateFeed answers 202, got {status} with {created}"
        );
        let id = created["id"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the create reports an id, got {created}"))
            .to_string();
        assert_eq!(
            stored_config(&created, "out1", case),
            binding.config,
            "case {case:?}: the create reports the config it stored"
        );

        // A read reports the same config, so the binding survived the write.
        let feed = get_feed(&router, &id, case).await;
        assert_eq!(
            stored_config(&feed, "out1", case),
            binding.config,
            "case {case:?}: the stored output keeps the reference, got {feed}"
        );

        // UpdateFeed, a full-replacement PUT of the config just read, keeps it.
        let read_back = stored_config(&feed, "out1", case);
        let (status, updated) = update_feed(&router, &id, "out1", &read_back).await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateFeed answers 200, got {status} with {updated}"
        );
        assert_eq!(
            stored_config(&updated, "out1", case),
            binding.config,
            "case {case:?}: the round trip keeps the reference"
        );

        // AssociateFeed appends an output carrying the reference; the append runs on a
        // settled feed, so the reconfiguration the PUT started is waited out first.
        settled_feed(&router, &id, case).await;
        let (status, claimed) =
            associate_feed(&router, &id, "source-media", "out2", &binding.config).await;
        assert_eq!(
            status, 200,
            "case {case:?}: AssociateFeed answers 200, got {status} with {claimed}"
        );
        let feed = get_feed(&router, &id, case).await;
        assert_eq!(
            stored_config(&feed, "out2", case),
            binding.config,
            "case {case:?}: the appended output carries the reference too, got {feed}"
        );
    }
}

/// The resource an output names reports the FEED back: a function lists the feed under
/// `references` and reports `REFERENCED`, and a question set lists it under the
/// references of the version the output named — and of no other version.
#[tokio::test]
async fn the_named_resource_reports_the_feed_that_references_it() {
    let router = router();
    let (function_id, function_arn) = create_function(&router, "referenced-function").await;
    let question_set_id = create_question_set(&router, "referenced-question-set").await;
    let (status, published) = call(
        &router,
        "POST",
        &format!("/v1/question-set/{question_set_id}/versions"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status, 200,
        "the question set publishes a version, got {status} with {published}"
    );
    let version = published["version"].as_str().unwrap_or_default().to_string();

    let (status, created) = call(
        &router,
        "POST",
        "/v1/feed",
        Some(json!({
            "name": "referencing-feed",
            "outputs": [
                {
                    "name": "fn1",
                    "outputConfig": function_output_config(&function_arn),
                    "status": "ENABLED"
                },
                {
                    "name": "meta1",
                    "outputConfig": custom_questions_config(&question_set_id, &version),
                    "status": "ENABLED"
                }
            ]
        })),
    )
    .await;
    assert_eq!(
        status, 202,
        "the referencing feed is created, got {status} with {created}"
    );
    let feed_id = created["id"].as_str().unwrap_or_default().to_string();

    let (status, function) = call(&router, "GET", &format!("/v1/function/{function_id}"), None)
        .await;
    assert_eq!(
        (status, function["references"].clone(), function["status"].clone()),
        (200, json!([feed_id.clone()]), json!("CREATING")),
        "the create's own status is CREATING while the accepted creation is still in flight, \
         got {status} with {function}"
    );
    // Once the clock has settled the function, the reference set is what decides the
    // status it reports: REFERENCED while a feed's function output names it.
    let function = poll_until(
        &router,
        &format!("/v1/function/{function_id}"),
        "a function a feed references",
        |status, function| status == 200 && function["status"] != json!("CREATING"),
    )
    .await
    .1;
    assert_eq!(
        (function["references"].clone(), function["status"].clone()),
        (json!([feed_id.clone()]), json!("REFERENCED")),
        "the settled function reports the feed that references it, got {function}"
    );

    // The references of a question set are per VERSION: the version the output named
    // lists the feed, and DRAFT — which no output named — lists nothing.
    for (asked, expected) in [
        (version.as_str(), json!([feed_id.clone()])),
        ("DRAFT", json!([])),
    ] {
        let (status, question_set) = call(
            &router,
            "GET",
            &format!("/v1/question-set/{question_set_id}?questionSetVersion={asked}"),
            None,
        )
        .await;
        assert_eq!(
            (status, question_set["references"].clone()),
            (200, expected),
            "case {asked:?}: the question set reports the feeds that reference THAT version, \
             got {status} with {question_set}"
        );
    }
}

/// A reference that resolves to nothing names no resource this endpoint holds: every write
/// path refuses it with the modelled `ValidationException` (HTTP 400) and stores nothing.
#[tokio::test]
async fn a_reference_that_resolves_to_nothing_is_refused() {
    let router = router();
    let (_function_id, function_arn) = create_function(&router, "probe-function").await;
    let question_set_id = create_question_set(&router, "probe-question-set").await;

    // A feed to refuse the writes against, carrying an output the refused calls must
    // leave untouched.
    let (status, probe) = create_feed(
        &router,
        "probe-feed",
        "out1",
        &function_output_config(&function_arn),
    )
    .await;
    assert_eq!(
        status, 202,
        "the probe feed is created, got {status} with {probe}"
    );
    let probe_id = probe["id"].as_str().unwrap_or_default().to_string();

    // An id of the form this service mints that names no resource of this store: 19
    // lower-case alphanumerics, as `FunctionId` and `QuestionSetId` are both spelled
    // (`^[a-z0-9]{19}$`).
    let absent_id = "aaaaaaaaaaaaaaaaaaa";
    let absent_arn = format!(
        "arn:aws:{SIGNING_NAME}:{REGION}:{}:function/{absent_id}",
        engine::EMULATOR_ACCOUNT_ID
    );
    // The rows differ along which field of a resolving reference is moved: the resource
    // kind, the id, the Region, and — for a question set — the version.
    let rows: Vec<(String, Value, String)> = vec![
        (
            "a function ARN whose id names no function".to_string(),
            function_output_config(&absent_arn),
            cannot_find_function_message(&absent_arn),
        ),
        (
            "a function ARN of another Region".to_string(),
            function_output_config(&function_arn.replace(REGION, "eu-west-1")),
            cannot_find_function_message(&function_arn.replace(REGION, "eu-west-1")),
        ),
        (
            "a function ARN under the question set resource kind".to_string(),
            function_output_config(&function_arn.replace(":function/", ":question-set/")),
            cannot_find_function_message(&function_arn.replace(":function/", ":question-set/")),
        ),
        (
            "custom questions naming no question set".to_string(),
            custom_questions_config(absent_id, "DRAFT"),
            cannot_find_question_set_message(absent_id),
        ),
        (
            "custom questions naming a version that was never published".to_string(),
            custom_questions_config(&question_set_id, "7"),
            cannot_find_question_set_version_message(&question_set_id, "7"),
        ),
    ];

    for (label, config, expected_message) in rows {
        let case = label.as_str();

        // CreateFeed: refused, and no feed is minted for it.
        let (status, refused) = create_feed(&router, "refused-feed", "out1", &config).await;
        assert_eq!(
            (status, refused["__type"].clone(), refused["message"].clone()),
            (
                400,
                json!("ValidationException"),
                json!(expected_message.clone())
            ),
            "case {case:?}: CreateFeed refuses it with the modelled 400 naming the value the \
             request supplied, got {status} with {refused}"
        );
        let (status, listed) = call(&router, "GET", "/v1/feeds?maxResults=100", None).await;
        assert_eq!(
            (status, listed["feeds"].as_array().map(Vec::len)),
            (200, Some(1)),
            "case {case:?}: the refused create minted no feed, got {status} with {listed}"
        );

        // UpdateFeed and AssociateFeed: refused on a stored feed, which keeps what it
        // already holds.
        let before = get_feed(&router, &probe_id, case).await;
        for (path, (status, refused)) in [
            (
                "UpdateFeed",
                update_feed(&router, &probe_id, "out1", &config).await,
            ),
            (
                "AssociateFeed",
                associate_feed(&router, &probe_id, "source-media", "out2", &config).await,
            ),
        ] {
            assert_eq!(
                (status, refused["__type"].clone(), refused["message"].clone()),
                (
                    400,
                    json!("ValidationException"),
                    json!(expected_message.clone())
                ),
                "case {case:?}: {path} refuses it with the modelled 400 naming the value the \
                 request supplied, got {status} with {refused}"
            );
        }
        let after = get_feed(&router, &probe_id, case).await;
        assert_eq!(
            after, before,
            "case {case:?}: the refused writes left the feed as it was, got {after}"
        );
    }
}

// ---------------------------------------------------------------------------
// The audio input each output of a feed reads from, and the input set itself.
// ---------------------------------------------------------------------------

/// The output-config members that carry the audio binding
/// (`CroppingConfig$audioInput`, `ClippingConfig$audioInput`,
/// `SubtitlingConfig$audioInput`), so a rule about the binding is asserted on every one of
/// them.
const MEMBERS_CARRYING_THE_BINDING: [&str; 3] = ["cropping", "clipping", "subtitling"];

/// One row of the audio-binding table: a config a request carries, the union member it
/// selects, and the input the REQUEST named for it, if any.
struct AudioBinding {
    /// What the case is about, named in every assertion.
    label: &'static str,
    /// The `OutputConfig` member `config` selects.
    member: &'static str,
    /// The `outputConfig` the write path sends.
    config: Value,
    /// The input the request itself named, or `None` when it left the binding unsaid.
    named: Option<&'static str>,
}

impl AudioBinding {
    /// The input an output stored from this row reads: the one the request named, or the
    /// feed's own default audio input when it named none.
    fn expected(&self) -> Value {
        json!(self.named.unwrap_or(DEFAULT_AUDIO_INPUT_NAME))
    }
}

/// `config` with its `member` naming `input` as the audio input the output reads.
fn naming_audio_input(mut config: Value, member: &str, input: &str) -> Value {
    config[member]["audioInput"] = json!(input);
    config
}

/// The table: every output-config member that carries the binding, with the request
/// leaving it unsaid and with the request stating it, plus the SHORTEST config its shape
/// admits.
fn audio_bindings() -> Vec<AudioBinding> {
    let mut rows = vec![AudioBinding {
        label: "subtitling stating only its required language",
        member: "subtitling",
        config: json!({"subtitling": {"language": "eng"}}),
        named: None,
    }];
    for member in MEMBERS_CARRYING_THE_BINDING {
        rows.push(AudioBinding {
            label: "a config that leaves the audio binding to the service",
            member,
            config: output_config(member),
            named: None,
        });
        rows.push(AudioBinding {
            label: "a config naming the audio input the feed exposes",
            member,
            config: naming_audio_input(
                output_config(member),
                member,
                DEFAULT_AUDIO_INPUT_NAME,
            ),
            named: Some(DEFAULT_AUDIO_INPUT_NAME),
        });
    }
    rows
}

/// `POST /v1/feed` holding `outputs`, asserting it is accepted; returns (id, response).
async fn create_feed_holding(
    router: &MultiServiceRouter,
    name: &str,
    outputs: Value,
    case: &str,
) -> (String, Value) {
    let (status, created) = call(
        router,
        "POST",
        "/v1/feed",
        Some(json!({"name": name, "outputs": outputs})),
    )
    .await;
    assert_eq!(
        status, 202,
        "case {case:?}: CreateFeed answers 202, got {status} with {created}"
    );
    let id = created["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the create reports an id, got {created}"))
        .to_string();
    (id, created)
}

/// The audio input the output named `output_name` of `feed` reports under `member`.
fn reported_binding(feed: &Value, output_name: &str, member: &str, case: &str) -> Value {
    stored_config(feed, output_name, case)[member]["audioInput"].clone()
}

/// Every answer that reports an output reports the audio input that output reads: the
/// create's own answer, the update's, the append's and every later read — for each config
/// member carrying the binding, whether the request stated it or not.
#[tokio::test]
async fn every_feed_response_reports_the_audio_input_each_output_reads() {
    for row in audio_bindings() {
        let case = format!("{} ({})", row.label, row.member);
        let case = case.as_str();
        let router = router();
        let expected = row.expected();
        // A second output, so the binding is reported per OUTPUT rather than only for
        // the first one of the list.
        let (id, created) = create_feed_holding(
            &router,
            "audio-bound-feed",
            json!([
                {"name": "out1", "outputConfig": row.config, "status": "ENABLED"},
                {"name": "out2", "outputConfig": output_config("clipping"), "status": "DISABLED"}
            ]),
            case,
        )
        .await;
        assert_eq!(
            reported_binding(&created, "out1", row.member, case),
            expected,
            "case {case:?}: the create reports the audio input the output reads, got \
             {created}"
        );
        assert_eq!(
            reported_binding(&created, "out2", "clipping", case),
            json!(DEFAULT_AUDIO_INPUT_NAME),
            "case {case:?}: the second output reads the feed's own input too, got {created}"
        );

        // A read reports the same binding, so it survived the write.
        let feed = get_feed(&router, &id, case).await;
        assert_eq!(
            reported_binding(&feed, "out1", row.member, case),
            expected,
            "case {case:?}: the stored output keeps the binding, got {feed}"
        );

        // UpdateFeed, a full-replacement PUT of the config just read, keeps it: the
        // round trip is a fixed point rather than a silent rewrite.
        let read_back = stored_config(&feed, "out1", case);
        let (status, updated) = update_feed(&router, &id, "out1", &read_back).await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateFeed answers 200, got {status} with {updated}"
        );
        assert_eq!(
            stored_config(&updated, "out1", case),
            read_back,
            "case {case:?}: writing back the config just read leaves it unchanged"
        );
        assert_eq!(
            reported_binding(&updated, "out1", row.member, case),
            expected,
            "case {case:?}: the update reports the binding, got {updated}"
        );

        // AssociateFeed appends an output, which reads an input of the feed it is
        // appended to; the append runs on a settled feed, so the reconfiguration the
        // PUT started is waited out first.
        settled_feed(&router, &id, case).await;
        let (status, claimed) =
            associate_feed(&router, &id, "source-media", "out3", &row.config).await;
        assert_eq!(
            status, 200,
            "case {case:?}: AssociateFeed answers 200, got {status} with {claimed}"
        );
        let feed = get_feed(&router, &id, case).await;
        assert_eq!(
            reported_binding(&feed, "out3", row.member, case),
            expected,
            "case {case:?}: the appended output reports its binding too, got {feed}"
        );
    }
}

/// A READ of the feed reports the input set the outputs read from
/// (`GetFeedResponse$inputs`), and every binding an output reports names an entry of that
/// set. The create's and the update's own answers report the outputs, not the input set.
#[tokio::test]
async fn a_read_reports_the_input_set_the_outputs_read_from() {
    // The rows differ along what the rule generalises over: how many outputs the feed
    // holds and which config members they carry — including one carrying no binding at
    // all, since the input set is a property of the FEED.
    let rows: Vec<(&str, Value)> = vec![
        (
            "one cropping output",
            json!([{"name": "out1", "outputConfig": output_config("cropping"),
                    "status": "ENABLED"}]),
        ),
        (
            "one output per config member that carries the binding",
            Value::Array(
                MEMBERS_CARRYING_THE_BINDING
                    .iter()
                    .enumerate()
                    .map(|(index, member)| {
                        json!({"name": format!("out{index}"),
                               "outputConfig": output_config(member), "status": "ENABLED"})
                    })
                    .collect(),
            ),
        ),
        (
            "one contextual-metadata output, whose config carries no binding",
            json!([{"name": "out1", "outputConfig": output_config("contextualMetadata"),
                    "status": "DISABLED"}]),
        ),
    ];

    for (case, outputs) in rows {
        let router = router();
        let (id, created) =
            create_feed_holding(&router, "input-set-feed", outputs.clone(), case).await;
        assert_eq!(
            created.get("inputs"),
            None,
            "case {case:?}: the create's own answer reports no input set — a read is what \
             reports it, got {created}"
        );

        let feed = get_feed(&router, &id, case).await;
        assert_eq!(
            feed["inputs"],
            json!({"audio": [{"name": DEFAULT_AUDIO_INPUT_NAME}]}),
            "case {case:?}: the read reports the inputs the feed was minted with, got {feed}"
        );

        // Every binding an output reports points INTO that set.
        let names: Vec<String> = feed["inputs"]["audio"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: the input set is a list, got {feed}"))
            .iter()
            .map(|input| input["name"].as_str().unwrap_or_default().to_string())
            .collect();
        for output in feed["outputs"].as_array().unwrap_or(&Vec::new()) {
            for member in MEMBERS_CARRYING_THE_BINDING {
                let Some(binding) = output["outputConfig"][member]["audioInput"].as_str()
                else {
                    continue;
                };
                assert!(
                    names.iter().any(|name| name == binding),
                    "case {case:?}: the {member} output reads an input the feed exposes \
                     ({names:?}), got {binding:?}"
                );
            }
        }

        let (status, updated) = call(
            &router,
            "PUT",
            &format!("/v1/feed/{id}"),
            Some(json!({"name": "input-set-feed", "outputs": outputs})),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateFeed answers 200, got {status} with {updated}"
        );
        assert_eq!(
            updated.get("inputs"),
            None,
            "case {case:?}: the update's own answer reports no input set either, got \
             {updated}"
        );
    }
}

/// The input set a read reports is the list the media data plane indexes by POSITION
/// (`/v1/feed/{id}/input/{n}/metadata`): every position of that list is served, and the
/// first position past it names no input of the feed.
#[tokio::test]
async fn the_reported_input_set_is_the_list_the_media_plane_indexes() {
    let router = router();
    let (id, _created) = create_feed_holding(
        &router,
        "media-plane-input-set",
        json!([{"name": "out1", "outputConfig": output_config("cropping"), "status": "ENABLED"}]),
        "the feed's input set",
    )
    .await;
    let feed = get_feed(&router, &id, "the feed's input set").await;
    let inputs = feed["inputs"]["audio"]
        .as_array()
        .unwrap_or_else(|| panic!("the read reports the input set, got {feed}"))
        .clone();
    assert!(
        !inputs.is_empty(),
        "a feed exposes at least one audio input, got {feed}"
    );

    // One window of the timeline, as the documented query carries it.
    let query = json!({
        "outputName": "out1",
        "timeSpecification": {"ptsBased": {"startPts": 0, "endPts": 1001, "timescale": 1000}}
    });
    for position in 0..inputs.len() {
        let (status, answered) = call(
            &router,
            "POST",
            &format!("/v1/feed/{id}/input/{position}/metadata"),
            Some(query.clone()),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {position:?}: the input the read reports at this position is served, got \
             {status} with {answered}"
        );
    }
    let past_the_set = inputs.len();
    let (status, refused) = call(
        &router,
        "POST",
        &format!("/v1/feed/{id}/input/{past_the_set}/metadata"),
        Some(query),
    )
    .await;
    assert_eq!(
        status, 404,
        "case {past_the_set:?}: a position past the reported input set names no input of \
         the feed, got {status} with {refused}"
    );
}

// ---------------------------------------------------------------------------
// The local model additions the two members are declared from.
// ---------------------------------------------------------------------------

/// The published model snapshot this crate is generated from, embedded at compile time so
/// the local declarations are checked against the model rather than against a copy of it.
const SNAPSHOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-elementalinference-elementalinference.json"
));

/// The overlay model the local declarations are generated from
/// (`smithy-model/LOCAL-ADDITIONS.md`), embedded for the same reason: what it restates of
/// the snapshot must still BE what the snapshot says.
const OVERLAY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

/// The shapes the overlay restates WITH a member the snapshot does not declare, and the
/// member each one adds.
const SHAPES_WITH_A_LOCAL_MEMBER: [(&str, &str); 4] = [
    (
        "com.amazonaws.elementalinference#CroppingConfig",
        "audioInput",
    ),
    (
        "com.amazonaws.elementalinference#ClippingConfig",
        "audioInput",
    ),
    (
        "com.amazonaws.elementalinference#SubtitlingConfig",
        "audioInput",
    ),
    ("com.amazonaws.elementalinference#GetFeedResponse", "inputs"),
];

/// The shapes the overlay declares that the snapshot declares nowhere: the feed's input
/// set and its entries.
const SHAPES_THE_SNAPSHOT_LACKS: [&str; 3] = [
    "com.amazonaws.elementalinference#FeedInputs",
    "com.amazonaws.elementalinference#AudioInputList",
    "com.amazonaws.elementalinference#AudioInput",
];

/// The shapes the overlay restates for their TYPE alone: codegen resolves a member
/// targeting a structure through the Rust field's type (the modelled type in
/// `shared_types`), reading only the shape's type from the model.
const SHAPES_RESTATED_FOR_THEIR_TYPE: [&str; 5] = [
    "com.amazonaws.elementalinference#TemplateGroup",
    "com.amazonaws.elementalinference#DataSourceConfiguration",
    "com.amazonaws.elementalinference#AspectRatio",
    "com.amazonaws.elementalinference#FeedAssociation",
    "com.amazonaws.elementalinference#GetOutput",
];

/// The `shapes` object of one model document.
fn model_shapes(model: &str) -> Value {
    let parsed: Value = serde_json::from_str(model).expect("a model document must be JSON");
    parsed["shapes"].clone()
}

/// Whether `member` is declared `@required`.
fn is_required(member: &Value) -> bool {
    !member["traits"]["smithy.api#required"].is_null()
}

/// The facts codegen READS out of a shape declaration: its type, the constraint traits
/// that decide what the boundary admits, a list's and a map's member targets, an enum's
/// values in the order it declares them, and each structure member's target and
/// requiredness.
///
/// Documentation is prose and a resource-modelling trait decides nothing on the wire, so
/// neither is compared; an enum member's own NAME is likewise not on the wire, only the
/// value it carries.
fn codegen_facts(shape: &Value) -> Value {
    let kind = shape["type"].as_str().unwrap_or_default().to_string();
    let constraints: Value = Value::Object(
        shape["traits"]
            .as_object()
            .map(|traits| {
                traits
                    .iter()
                    .filter(|(trait_id, _)| {
                        matches!(
                            trait_id.as_str(),
                            "smithy.api#length" | "smithy.api#pattern" | "smithy.api#range"
                        )
                    })
                    .map(|(trait_id, value)| (trait_id.clone(), value.clone()))
                    .collect()
            })
            .unwrap_or_default(),
    );
    let members = match kind.as_str() {
        "enum" => Value::Array(
            shape["members"]
                .as_object()
                .map(|members| {
                    members
                        .values()
                        .map(|member| member["traits"]["smithy.api#enumValue"].clone())
                        .collect()
                })
                .unwrap_or_default(),
        ),
        "structure" => Value::Object(
            shape["members"]
                .as_object()
                .map(|members| {
                    members
                        .iter()
                        .map(|(name, member)| {
                            (
                                name.clone(),
                                json!({
                                    "target": member["target"].clone(),
                                    "required": is_required(member)
                                }),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default(),
        ),
        _ => Value::Null,
    };
    json!({
        "type": kind,
        "constraints": constraints,
        "members": members,
        "member": shape["member"]["target"].clone(),
        "key": shape["key"]["target"].clone(),
        "value": shape["value"]["target"].clone()
    })
}

/// The overlay restates the snapshot EXACTLY but for the two members it adds, so nothing
/// the service parses or reports through a locally declared shape is narrower or wider
/// than the model — and a snapshot that ever declares those members itself fails here, so
/// the local declaration can give way to the modelled shape.
#[test]
fn the_overlay_restates_the_snapshot_but_for_the_members_it_adds() {
    let snapshot = model_shapes(SNAPSHOT);
    let overlay = model_shapes(OVERLAY);
    let restated = overlay
        .as_object()
        .expect("the overlay carries a shapes object");

    for (shape_id, declared) in restated {
        let case = shape_id.as_str();
        if SHAPES_THE_SNAPSHOT_LACKS.contains(&case) {
            assert!(
                snapshot[case].is_null(),
                "case {case:?}: the snapshot now declares this shape, so the local \
                 declaration should give way to the modelled one"
            );
            continue;
        }
        let modelled = &snapshot[case];
        assert!(
            !modelled.is_null(),
            "case {case:?}: the overlay restates a shape the snapshot no longer declares"
        );

        if let Some((_, added_member)) = SHAPES_WITH_A_LOCAL_MEMBER
            .iter()
            .find(|(shape, _)| *shape == case)
        {
            // The shapes that differ on purpose: every member the snapshot declares,
            // restated as the snapshot declares it, plus the one member AWS reports and
            // the snapshot does not.
            let declared_members = codegen_facts(declared)["members"].clone();
            let modelled_members = codegen_facts(modelled)["members"].clone();
            let modelled_members = modelled_members
                .as_object()
                .unwrap_or_else(|| panic!("case {case:?}: the snapshot declares members"));
            for (member, facts) in modelled_members {
                assert_eq!(
                    declared_members[member], *facts,
                    "case {case:?}: member {member} must be restated as the snapshot \
                     declares it, got {:?}",
                    declared_members[member]
                );
            }
            let added: Vec<&String> = declared_members
                .as_object()
                .unwrap_or_else(|| panic!("case {case:?}: the overlay declares members"))
                .keys()
                .filter(|member| !modelled_members.contains_key(*member))
                .collect();
            assert_eq!(
                added,
                vec![added_member],
                "case {case:?}: the overlay may add {added_member:?} and nothing else, \
                 added {added:?}"
            );
            continue;
        }

        if SHAPES_RESTATED_FOR_THEIR_TYPE.contains(&case) {
            assert_eq!(
                declared["type"], modelled["type"],
                "case {case:?}: must be restated with the type the snapshot gives it"
            );
            assert!(
                declared["members"]
                    .as_object()
                    .is_some_and(serde_json::Map::is_empty),
                "case {case:?}: restated for its type alone, so it must declare no members"
            );
            assert!(
                modelled["members"]
                    .as_object()
                    .is_some_and(|members| !members.is_empty()),
                "case {case:?}: the snapshot declares the members this stub stands in for"
            );
            continue;
        }

        assert_eq!(
            codegen_facts(declared),
            codegen_facts(modelled),
            "case {case:?}: must be restated exactly as the snapshot declares it"
        );
    }

    // Every shape the local declarations name is in the overlay: a shape the overlay does
    // not restate would be read from the snapshot and could drift from it unnoticed.
    for (shape_id, _) in SHAPES_WITH_A_LOCAL_MEMBER {
        assert!(
            !overlay[shape_id].is_null(),
            "case {shape_id:?}: the overlay declares the shape the crate generates locally"
        );
    }
}
