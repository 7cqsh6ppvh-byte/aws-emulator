// SPDX-License-Identifier: CC0-1.0

//! What a `GetLatestConfiguration` request has to supply for its token to be judged at
//! all, and how long the token it supplies stays good for — driven end to end over HTTP
//! through the router harness the polling suite sets up
//! ([`super::configuration_session_poll::Emulator`]), which mounts AppConfigData and the
//! AppConfig control plane over one shared engine.
//!
//! Two rules, neither of them about one token value or one payload:
//!
//! * a request that supplies NO usable value for a `@required` input member is refused
//!   as the validation failure it is, naming that member and where its value comes from,
//!   before anything is looked up in state — so the refusal carries no verdict about a
//!   value the caller never sent. A verdict (the modelled
//!   `Details.InvalidParameters[…].Problem`) is reserved for a value that WAS supplied,
//!   which is what keeps "I sent no token" distinguishable from "the token I sent means
//!   nothing here";
//! * a configuration token is bounded by TIME and by nothing else. The model documents
//!   the bound on the member itself — "To support long poll use cases, the token is valid
//!   for up to 24 hours. If a `GetLatestConfiguration` call uses an expired token, the
//!   system returns `BadRequestException`" — so a token inside its lifetime is served
//!   however many polls it has already served, and only a token past its lifetime is
//!   refused `Expired`. "This token should only be used once" is guidance about which
//!   token a client should present NEXT, not a second expiry. What a session's negotiated
//!   poll floor bounds is the RATE the session may poll at, not how many times one of its
//!   tokens may be presented ([`super::next_poll_token_poll_rate`]), so the presentations
//!   below are made at the cadence the session asked for;
//! * WHICH modelled problem a refused token is given is a property of the TOKEN, not of
//!   what the session store still happens to hold: a token this service minted whose
//!   lifetime has run out is `Expired` whether or not the entry it resolved to has since
//!   been reclaimed, and `Corrupted` stays reserved for a value the service cannot
//!   recognise at all. So no amount of unrelated traffic — another client minting a
//!   session, another session polling — changes the answer a given token earns.
//!
//! The one input no operation takes is the passage of time, so a token's expiry instant
//! is moved in the session store rather than waited out: the answer the handler computes
//! from it is the same either way.

use std::time::{Duration, SystemTime};

use service_com_amazonaws_appconfigdata_appconfigdata::state::{
    ComAmazonawsAppconfigdataAppconfigdataState, DEFAULT_POLL_INTERVAL_IN_SECONDS,
    MAX_RECLAIMED_TOKENS, MAX_SESSIONS, TOKEN_LIFETIME,
};

use super::configuration_session_poll::{
    is_modelled_token, resolved_triple, Emulator, Hierarchy, Reply,
};

/// The sentence AppConfigData answers a request that supplied no token with. It names
/// the input member and the operation that mints a token, and interpolates nothing from
/// the request.
const TOKEN_REQUIRED_MESSAGE: &str = "ConfigurationToken must be provided. \
     Use the StartConfigurationSession API to obtain an InitialConfigurationToken";

/// How the refusal is expected to read for one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// No usable value was supplied for the member: the missing-parameter refusal, with
    /// no verdict attached.
    MissingParameter,
    /// A value was supplied and resolves to no session: the modelled `Corrupted` verdict
    /// on the token that was presented.
    CorruptedVerdict,
}

/// One `configuration_token` query parameter, as it travels on the wire.
struct TokenParameterCase {
    name: &'static str,
    /// The whole query string, or `None` for a request that carries no
    /// `configuration_token` parameter at all.
    query: Option<&'static str>,
    expected: Expected,
}

/// The rows differ along what the rule generalises over: whether the parameter is there
/// at all, and — when it is — whether its value supplies any character a token could be
/// made of. Each whitespace form is a distinct way of spelling "blank" on the wire
/// (`%20` a space, `%09` a tab, `%0A` a newline, `+` a space per
/// application/x-www-form-urlencoded), and none of them can satisfy the modelled `Token`
/// pattern `^\S{1,8192}$` (smithy_query query="shape" shape="Token"). The last rows are
/// the other side of the rule: a value that really was supplied earns a verdict.
const TOKEN_PARAMETER_CASES: &[TokenParameterCase] = &[
    TokenParameterCase {
        name: "no configuration_token parameter at all",
        query: None,
        expected: Expected::MissingParameter,
    },
    TokenParameterCase {
        name: "the parameter present with an empty value",
        query: Some("configuration_token="),
        expected: Expected::MissingParameter,
    },
    TokenParameterCase {
        name: "a single space",
        query: Some("configuration_token=%20"),
        expected: Expected::MissingParameter,
    },
    TokenParameterCase {
        name: "a tab",
        query: Some("configuration_token=%09"),
        expected: Expected::MissingParameter,
    },
    TokenParameterCase {
        name: "spaces and tabs together",
        query: Some("configuration_token=%20%09%20"),
        expected: Expected::MissingParameter,
    },
    TokenParameterCase {
        name: "a newline",
        query: Some("configuration_token=%0A"),
        expected: Expected::MissingParameter,
    },
    TokenParameterCase {
        name: "a form-encoded space",
        query: Some("configuration_token=+"),
        expected: Expected::MissingParameter,
    },
    TokenParameterCase {
        name: "a value this emulator never minted",
        query: Some("configuration_token=not-a-real-token"),
        expected: Expected::CorruptedVerdict,
    },
    TokenParameterCase {
        name: "a hex-shaped value this emulator never minted",
        query: Some(
            "configuration_token=\
             0000000000000000000000000000000000000000000000000000000000000000",
        ),
        expected: Expected::CorruptedVerdict,
    },
    TokenParameterCase {
        name: "a value with a space inside it",
        query: Some("configuration_token=not%20a%20token"),
        expected: Expected::CorruptedVerdict,
    },
];

/// A request that supplies no usable `ConfigurationToken` is refused as a missing
/// parameter — the modelled `BadRequestException` (400) whose `Message` names the member
/// and the operation that mints a token, carrying NO `Reason` and no `Details` union,
/// because there is no presented token for a verdict to be about. A request that does
/// supply a value gets the verdict instead.
#[tokio::test]
async fn a_request_that_supplies_no_usable_token_is_refused_as_a_missing_parameter() {
    let emulator = Emulator::new();
    // A hierarchy with a deployed configuration exists throughout, so no row is refused
    // merely because there is nothing to serve.
    let hierarchy = emulator
        .create_hierarchy("MyApp", "Prod", "MyProfile")
        .await;
    emulator
        .deploy(
            &hierarchy,
            &hierarchy.profile_id,
            br#"{"feature":"on"}"#,
            "application/json",
            Some("v-one"),
        )
        .await;

    for case in TOKEN_PARAMETER_CASES {
        let name = case.name;
        let reply = emulator.get_configuration(case.query).await;
        assert_eq!(
            reply.status,
            400,
            "case {name}: expected 400, got {} body {}",
            reply.status,
            reply.text()
        );
        assert_eq!(
            reply.error_code(),
            "BadRequestException",
            "case {name}: expected BadRequestException, got {}",
            reply.text()
        );
        assert_eq!(
            reply.header("x-amzn-errortype"),
            Some("BadRequestException"),
            "case {name}: expected the error type header, got {:?}",
            reply.header("x-amzn-errortype")
        );
        assert_eq!(
            reply.header("next-poll-configuration-token"),
            None,
            "case {name}: a refusal rotates no token, got {:?}",
            reply.header("next-poll-configuration-token")
        );
        let body = reply.json();
        match case.expected {
            Expected::MissingParameter => {
                assert_eq!(
                    body["Message"].as_str(),
                    Some(TOKEN_REQUIRED_MESSAGE),
                    "case {name}: expected the missing-parameter sentence, got {}",
                    reply.text()
                );
                assert!(
                    body["Details"].is_null(),
                    "case {name}: a request that presented no token must carry no verdict \
                     about one, got {}",
                    reply.text()
                );
                assert!(
                    body["Reason"].is_null(),
                    "case {name}: a missing parameter is not a parameter the service could \
                     not use, so no Reason is reported, got {}",
                    reply.text()
                );
            }
            Expected::CorruptedVerdict => {
                assert_eq!(
                    body["Reason"].as_str(),
                    Some("InvalidParameters"),
                    "case {name}: expected the modelled Reason, got {}",
                    reply.text()
                );
                assert_eq!(
                    body["Details"]["InvalidParameters"]["ConfigurationToken"]["Problem"].as_str(),
                    Some("Corrupted"),
                    "case {name}: expected the verdict on the presented token, got {}",
                    reply.text()
                );
                assert_ne!(
                    body["Message"].as_str(),
                    Some(TOKEN_REQUIRED_MESSAGE),
                    "case {name}: a presented token must not be answered as an absent one, \
                     got {}",
                    reply.text()
                );
            }
        }
    }
}

/// One session, polled with a token it keeps re-presenting. The rows differ along the
/// poll floor the session negotiated (none, and each end of the modelled
/// `range 15..86400`) and along the form, size and content type of the configuration,
/// because none of that changes how long a token lasts.
struct LifetimeCase {
    name: &'static str,
    /// `RequiredMinimumPollIntervalInSeconds` the session asks for; `None` for a session
    /// that asks for no floor.
    requested: Option<i32>,
    /// The interval every served poll must report, which is also the one it enforces.
    reported: i32,
    content: &'static [u8],
    content_type: &'static str,
    version_label: Option<&'static str>,
}

const LIFETIME_CASES: &[LifetimeCase] = &[
    LifetimeCase {
        name: "no floor negotiated, json document",
        requested: None,
        reported: DEFAULT_POLL_INTERVAL_IN_SECONDS,
        content: br#"{"feature":"on"}"#,
        content_type: "application/json",
        version_label: Some("v-one"),
    },
    LifetimeCase {
        name: "the modelled minimum floor, plain text",
        requested: Some(15),
        reported: 15,
        content: b"on",
        content_type: "text/plain",
        version_label: None,
    },
    LifetimeCase {
        name: "a one-minute floor, yaml document",
        requested: Some(60),
        reported: 60,
        content: b"feature: on\nextra: 2\n",
        content_type: "application/x-yaml",
        version_label: Some("release-1"),
    },
    LifetimeCase {
        name: "the modelled maximum floor, non-utf8 blob",
        requested: Some(86_400),
        reported: 86_400,
        content: &[0x00, 0x9f, 0x92, 0x96, 0xff],
        content_type: "application/octet-stream",
        version_label: Some("binary-1"),
    },
];

/// A token inside its lifetime is served however many polls it has already served: the
/// initial token of a session still answers 200 with the deployed configuration and a
/// freshly rotated successor after the poll that first used it, and again after that.
/// Only the lifetime ends it — one margin short of the expiry the token is still served,
/// and at it the poll is refused `Expired`.
#[tokio::test]
async fn a_token_inside_its_lifetime_is_served_however_often_it_has_been_presented() {
    for case in LIFETIME_CASES {
        let name = case.name;
        let emulator = Emulator::new();
        let hierarchy = emulator
            .create_hierarchy("MyApp", "Prod", "MyProfile")
            .await;
        emulator
            .deploy(
                &hierarchy,
                &hierarchy.profile_id,
                case.content,
                case.content_type,
                case.version_label,
            )
            .await;
        let initial = start_session(&emulator, &hierarchy, case.requested).await;

        // Three presentations of the SAME token: the first poll, then two
        // re-presentations of a token the client still holds — the documented recovery
        // after a poll whose response it failed to persist. Each is served, each rotates
        // a fresh successor, and each reports the obligation the session negotiated.
        //
        // What ends a token is its LIFETIME, and that is the rule under test here, so each
        // re-presentation is made at the cadence the session negotiated: the floor a
        // session asks for binds the SESSION, so it binds every token of its poll chain
        // (`super::next_poll_token_poll_rate`), and a client that polls faster is refused
        // whichever of them it presents. A session that asked for no floor has nothing to
        // honour and polls at once.
        let mut rotated: Vec<String> = Vec::new();
        for (index, presentation) in [
            "the first poll",
            "the first re-presentation",
            "the second re-presentation",
        ]
        .into_iter()
        .enumerate()
        {
            if index > 0 {
                honour_the_negotiated_cadence(&emulator, &initial, case);
            }
            let reply = emulator.get_latest_configuration(&initial).await;
            assert_eq!(
                reply.status,
                200,
                "case {name}: {presentation} expected 200, got {} body {}",
                reply.status,
                reply.text()
            );
            assert_eq!(
                reply.body.as_ref(),
                case.content,
                "case {name}: {presentation} must serve the deployed bytes, got {:?}",
                reply.body.as_ref()
            );
            assert_eq!(
                reply.header("content-type"),
                Some(case.content_type),
                "case {name}: {presentation} must report the deployed content type, got {:?}",
                reply.header("content-type")
            );
            assert_eq!(
                reply.header("version-label"),
                case.version_label,
                "case {name}: {presentation} must report the deployed version label, got {:?}",
                reply.header("version-label")
            );
            let reported = case.reported.to_string();
            assert_eq!(
                reply.header("next-poll-interval-in-seconds"),
                Some(reported.as_str()),
                "case {name}: {presentation} must report the negotiated interval, got {:?}",
                reply.header("next-poll-interval-in-seconds")
            );
            let next = reply.next_token();
            assert!(
                is_modelled_token(&next) && next != initial && !rotated.contains(&next),
                "case {name}: {presentation} must rotate a fresh, well-formed token, got \
                 {next:?}"
            );
            rotated.push(next);
        }

        // The successor the FIRST poll handed back is untouched by the re-presentations:
        // a session with no floor may present it at once, and it answers with an empty
        // payload because that token already holds the deployed version.
        if case.requested.is_none() {
            let successor = emulator.get_latest_configuration(&rotated[0]).await;
            assert_eq!(
                successor.status,
                200,
                "case {name}: the first successor must still be usable, got {} body {}",
                successor.status,
                successor.text()
            );
            assert!(
                successor.body.is_empty(),
                "case {name}: the first successor already holds the deployed version, so its \
                 payload is empty, got {:?}",
                successor.body.as_ref()
            );
        }

        // One margin short of its expiry the token is still inside its lifetime, so it is
        // still served.
        set_expiry(&emulator, &initial, SystemTime::now() + MARGIN);
        honour_the_negotiated_cadence(&emulator, &initial, case);
        let inside = emulator.get_latest_configuration(&initial).await;
        assert_eq!(
            inside.status,
            200,
            "case {name}: a token one margin short of its expiry is still served, got {} \
             body {}",
            inside.status,
            inside.text()
        );

        // At its expiry it is refused, with the modelled verdict for a token past its
        // lifetime — and nothing is served.
        set_expiry(&emulator, &initial, SystemTime::now());
        let expired = emulator.get_latest_configuration(&initial).await;
        assert_expired(&expired, name);
    }
}

/// Put the instant the token `token` was minted by a poll one whole negotiated interval
/// into the past, so the poll that follows is the poll of a client honouring the cadence it
/// was told to poll at — which is what a test about the token's LIFETIME has to be, since a
/// session's floor refuses a poll of the token a served poll minted until the interval has
/// passed. A session that negotiated no floor has nothing to honour, so nothing is moved.
///
/// The interval is up to a day long and the passage of time is the one input no operation
/// takes, so the stored instant is moved instead of waited for.
fn honour_the_negotiated_cadence(emulator: &Emulator, token: &str, case: &LifetimeCase) {
    if let Some(requested) = case.requested {
        let interval = Duration::from_secs(u64::from(requested.unsigned_abs()));
        emulator.backdate_token_mint(token, interval);
    }
}

/// The whole refusal owed to a token past its lifetime: HTTP 400, the modelled code and
/// reason, the `Expired` discriminator under the input member, and no rotated token.
fn assert_expired(reply: &Reply, name: &str) {
    assert_eq!(
        reply.status,
        400,
        "case {name}: a token past its lifetime expected 400, got {} body {}",
        reply.status,
        reply.text()
    );
    assert_eq!(
        reply.error_code(),
        "BadRequestException",
        "case {name}: expected BadRequestException, got {}",
        reply.text()
    );
    let body = reply.json();
    assert_eq!(
        body["Reason"].as_str(),
        Some("InvalidParameters"),
        "case {name}: expected the modelled Reason, got {}",
        reply.text()
    );
    assert_eq!(
        body["Details"]["InvalidParameters"]["ConfigurationToken"]["Problem"].as_str(),
        Some("Expired"),
        "case {name}: expected the Expired verdict, got {}",
        reply.text()
    );
    assert_eq!(
        reply.header("next-poll-configuration-token"),
        None,
        "case {name}: a refusal rotates no token, got {:?}",
        reply.header("next-poll-configuration-token")
    );
}

/// How much of a token's lifetime is left when it is presented "just before" its expiry.
///
/// A request through the harness takes a noticeable fraction of a second and the clock
/// keeps running while it does, so the slice left has to be wider than one dispatch for
/// the poll to still be inside the lifetime when the handler reads the clock. It is a
/// property of the harness, not of the rule: the rule is about the boundary, which the
/// refused poll above sits exactly on.
const MARGIN: Duration = Duration::from_secs(3);

/// Set the instant `token` stops being usable, as if its lifetime were running out now.
///
/// The lifetime is a day long and the passage of time is the one input no operation
/// takes, so the stored instant is moved instead of waited for.
fn set_expiry(emulator: &Emulator, token: &str, expires_at: SystemTime) {
    let state = emulator.state();
    let mut store = state.lock();
    let session = store
        .sessions
        .get_mut(token)
        .expect("the session is still stored under the token the client holds");
    session.expires_at = expires_at;
}

/// Start a session over `hierarchy`, asking for `requested` as the minimum poll
/// interval, and answer its initial token.
async fn start_session(
    emulator: &Emulator,
    hierarchy: &Hierarchy,
    requested: Option<i32>,
) -> String {
    let minimum = requested
        .map(|seconds| format!(r#","RequiredMinimumPollIntervalInSeconds":{seconds}"#))
        .unwrap_or_default();
    let started = emulator
        .post_json(
            "/configurationsessions",
            &format!(
                r#"{{"ApplicationIdentifier":"{application}",
                      "EnvironmentIdentifier":"{environment}",
                      "ConfigurationProfileIdentifier":"{profile}"{minimum}}}"#,
                application = hierarchy.application_name,
                environment = hierarchy.environment_name,
                profile = hierarchy.profile_name,
            ),
        )
        .await;
    assert_eq!(
        started.status,
        201,
        "StartConfigurationSession({requested:?}): expected 201, got {} body {}",
        started.status,
        started.text()
    );
    started.string("InitialConfigurationToken")
}

/// The service's own fixed sentence for a token past its lifetime.
const EXPIRED_MESSAGE: &str = "Token expired";

/// The service's own fixed sentence for a token it cannot make sense of.
const CORRUPTED_MESSAGE: &str = "Token not valid";

/// A value this emulator never minted, shaped like a token it does mint (64 hex
/// characters), so what earns it the `Corrupted` verdict is only that the service does
/// not recognise it.
const NEVER_MINTED: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// What runs between the instant a token's lifetime ends and the poll that presents it.
///
/// Every row but the quiet one is a call that STORES a session — which is what makes the
/// store reclaim the entries that can no longer serve a poll — so the rows differ along
/// the kind, origin and number of those calls: a mint over the very same triple, a mint
/// over an unrelated hierarchy, a successful poll of another live session (which rotates
/// a successor and so stores one too), and a burst of mints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Interleaved {
    /// Nothing at all runs between the expiry and the poll.
    Nothing,
    /// Another session is started over the same triple.
    MintOverTheSameTriple,
    /// Another session is started over a hierarchy this token knows nothing about.
    MintOverAnotherTriple,
    /// Another live session polls successfully, rotating its own successor.
    PollAnotherLiveSession,
    /// Several sessions are started in a row.
    MintBurst(usize),
}

const INTERLEAVED_CASES: &[(&str, Interleaved)] = &[
    ("nothing in between", Interleaved::Nothing),
    (
        "another session minted over the same triple",
        Interleaved::MintOverTheSameTriple,
    ),
    (
        "another session minted over an unrelated triple",
        Interleaved::MintOverAnotherTriple,
    ),
    (
        "another live session polling successfully",
        Interleaved::PollAnotherLiveSession,
    ),
    ("a burst of session mints", Interleaved::MintBurst(5)),
];

/// A token past its lifetime is answered `Expired` whatever the store has done in
/// between: the verdict belongs to the token, so unrelated traffic — which is what
/// makes the store give up the entries that can no longer serve a poll — cannot turn it
/// into the `Corrupted` verdict reserved for a value the service never minted.
#[tokio::test]
async fn an_expired_token_keeps_its_verdict_whatever_else_the_store_has_seen() {
    let emulator = Emulator::new();
    let here = emulator
        .create_hierarchy("MyApp", "Prod", "MyProfile")
        .await;
    emulator
        .deploy(
            &here,
            &here.profile_id,
            br#"{"feature":"on"}"#,
            "application/json",
            Some("v-one"),
        )
        .await;
    // A second hierarchy, so a row's traffic can come from a client that shares nothing
    // with the session under test.
    let elsewhere = emulator
        .create_hierarchy("OtherApp", "Staging", "OtherProfile")
        .await;
    emulator
        .deploy(
            &elsewhere,
            &elsewhere.profile_id,
            b"other",
            "text/plain",
            None,
        )
        .await;

    for (name, interleaved) in INTERLEAVED_CASES {
        // The token under test, and a second session minted BEFORE its lifetime is cut
        // short — so the only thing that happens after the expiry is the row's own
        // traffic.
        let token = start_session(&emulator, &here, None).await;
        let companion = start_session(&emulator, &here, None).await;
        set_expiry(&emulator, &token, SystemTime::now());

        match interleaved {
            Interleaved::Nothing => {}
            Interleaved::MintOverTheSameTriple => {
                start_session(&emulator, &here, None).await;
            }
            Interleaved::MintOverAnotherTriple => {
                start_session(&emulator, &elsewhere, None).await;
            }
            Interleaved::PollAnotherLiveSession => {
                let served = emulator.get_latest_configuration(&companion).await;
                assert_eq!(
                    served.status,
                    200,
                    "case {name}: the unrelated session's own poll must be served, got {} \
                     body {}",
                    served.status,
                    served.text()
                );
            }
            Interleaved::MintBurst(count) => {
                for _ in 0..*count {
                    start_session(&emulator, &here, None).await;
                }
            }
        }

        // What the rows differ in is exactly this: traffic that stores a session reclaims
        // the expired entry, and the quiet row leaves it in place. The verdict below is
        // the same either way, which is the rule.
        let state = emulator.state();
        let still_held = state.lock().sessions.contains_key(&token);
        drop(state);
        assert_eq!(
            still_held,
            *interleaved == Interleaved::Nothing,
            "case {name}: expected the expired entry to be held = {}, got {still_held}",
            *interleaved == Interleaved::Nothing
        );

        let refused = emulator.get_latest_configuration(&token).await;
        assert_expired(&refused, name);
        assert_eq!(
            refused.json()["Message"].as_str(),
            Some(EXPIRED_MESSAGE),
            "case {name}: expected the service's sentence for an expired token, got {}",
            refused.text()
        );
    }
}

/// Two presentations of the same unusable token are answered identically, however much
/// traffic ran in between: an expired token keeps its `Expired` refusal verbatim, and a
/// value the service never minted keeps its `Corrupted` one — so a client branching on
/// the problem never sees the branch move under it.
#[tokio::test]
async fn an_unusable_tokens_refusal_reads_the_same_on_every_presentation() {
    let emulator = Emulator::new();
    let hierarchy = emulator
        .create_hierarchy("MyApp", "Prod", "MyProfile")
        .await;
    emulator
        .deploy(
            &hierarchy,
            &hierarchy.profile_id,
            br#"{"feature":"on"}"#,
            "application/json",
            Some("v-one"),
        )
        .await;
    let expired_token = start_session(&emulator, &hierarchy, None).await;
    set_expiry(&emulator, &expired_token, SystemTime::now());

    let mut expired_bodies: Vec<String> = Vec::new();
    let mut corrupted_bodies: Vec<String> = Vec::new();
    for presentation in [
        "the first presentation",
        "after one more session was minted",
        "after another two sessions were minted",
    ] {
        let expired = emulator.get_latest_configuration(&expired_token).await;
        assert_expired(&expired, presentation);
        assert_eq!(
            expired.json()["Message"].as_str(),
            Some(EXPIRED_MESSAGE),
            "case {presentation}: expected the sentence for an expired token, got {}",
            expired.text()
        );
        expired_bodies.push(expired.text());

        let corrupted = emulator.get_latest_configuration(NEVER_MINTED).await;
        assert_eq!(
            corrupted.status,
            400,
            "case {presentation}: a value never minted expected 400, got {} body {}",
            corrupted.status,
            corrupted.text()
        );
        assert_eq!(
            corrupted.json()["Details"]["InvalidParameters"]["ConfigurationToken"]["Problem"]
                .as_str(),
            Some("Corrupted"),
            "case {presentation}: expected the Corrupted verdict, got {}",
            corrupted.text()
        );
        assert_eq!(
            corrupted.json()["Message"].as_str(),
            Some(CORRUPTED_MESSAGE),
            "case {presentation}: expected the sentence for a token not understood, got {}",
            corrupted.text()
        );
        corrupted_bodies.push(corrupted.text());

        // More traffic before the next presentation, each round storing one more session
        // than the last.
        for _ in 0..=expired_bodies.len() {
            start_session(&emulator, &hierarchy, None).await;
        }
    }

    for (index, body) in expired_bodies.iter().enumerate() {
        assert_eq!(
            body, &expired_bodies[0],
            "case presentation {index}: the expired token's refusal must read exactly as the \
             first one, got {body}"
        );
    }
    for (index, body) in corrupted_bodies.iter().enumerate() {
        assert_eq!(
            body, &corrupted_bodies[0],
            "case presentation {index}: the unrecognised token's refusal must read exactly as \
             the first one, got {body}"
        );
    }
}

/// The store's side of the rule, driven against the state API because reaching its caps
/// takes more sessions than an HTTP test should mint: what a reclaimed token's own
/// expiry says about it outlives the entry, is never granted to a token the store never
/// minted, and is itself bounded.
#[test]
fn a_reclaimed_tokens_expiry_outlives_its_entry() {
    let now = SystemTime::now();
    let past_every_lifetime = now + TOKEN_LIFETIME + Duration::from_secs(1);

    // An entry swept because its own lifetime ran out: the entry goes, what its token
    // says about itself stays.
    let mut store = ComAmazonawsAppconfigdataAppconfigdataState::default();
    let bucket = store.mint_rollout_bucket(now);
    let stale = store.start_session(
        "MyApp",
        "Prod",
        "MyProfile",
        resolved_triple(),
        None,
        None,
        bucket,
        now,
    );
    store
        .sessions
        .get_mut(&stale)
        .expect("the session was persisted under its token")
        .expires_at = now - Duration::from_secs(1);
    let bucket = store.mint_rollout_bucket(now);
    let fresh = store.start_session(
        "MyApp",
        "Prod",
        "MyProfile",
        resolved_triple(),
        None,
        None,
        bucket,
        now,
    );
    assert!(
        store.session(&stale).is_none(),
        "case expired entry: an entry past its expiry must be reclaimed, it is still held"
    );
    assert!(
        store.reclaimed_token_has_expired(&stale, now),
        "case expired entry: the reclaimed token's lifetime has run out, so the store must \
         still say so"
    );
    assert!(
        !store.reclaimed_token_has_expired(&fresh, now),
        "case live entry: a token whose entry is held is answered from the entry, not from \
         the reclaimed record"
    );
    assert!(
        !store.reclaimed_token_has_expired(NEVER_MINTED, past_every_lifetime),
        "case never minted: a value the store never minted must stay unrecognised, however \
         late it is presented"
    );

    // An entry given up at the session cap while its own lifetime was still running: it
    // is not expired yet, and it is once its lifetime has run out.
    let mut store = ComAmazonawsAppconfigdataAppconfigdataState::default();
    let earlier = now - Duration::from_secs(60);
    let bucket = store.mint_rollout_bucket(earlier);
    let oldest = store.start_session(
        "MyApp",
        "Prod",
        "MyProfile",
        resolved_triple(),
        None,
        None,
        bucket,
        earlier,
    );
    for _ in 1..=MAX_SESSIONS {
        let bucket = store.mint_rollout_bucket(now);
        store.start_session(
            "MyApp",
            "Prod",
            "MyProfile",
            resolved_triple(),
            None,
            None,
            bucket,
            now,
        );
    }
    assert!(
        store.session(&oldest).is_none(),
        "case cap reached: the entry touched longest ago must be the one given up"
    );
    assert!(
        !store.reclaimed_token_has_expired(&oldest, now),
        "case cap reached: the token's own lifetime is still running, so it is not expired"
    );
    assert!(
        store.reclaimed_token_has_expired(&oldest, past_every_lifetime),
        "case cap reached: past its lifetime the token is expired, entry or no entry"
    );

    // And the record of reclaimed tokens is bounded, forgetting the tokens whose
    // lifetime ran out longest ago and keeping the most recent.
    let mut store = ComAmazonawsAppconfigdataAppconfigdataState::default();
    let rounds = MAX_RECLAIMED_TOKENS + 32;
    let mut first = String::new();
    let mut last = String::new();
    for round in 0..rounds {
        let bucket = store.mint_rollout_bucket(now);
        let token = store.start_session(
            "MyApp",
            "Prod",
            "MyProfile",
            resolved_triple(),
            None,
            None,
            bucket,
            now,
        );
        // Each round's token ran out of lifetime later than the one before it, so what
        // the record gives up under its cap is decided by the expiry rather than by the
        // token's spelling.
        let ran_out = u64::try_from(rounds - round).expect("the round count fits a u64");
        store
            .sessions
            .get_mut(&token)
            .expect("the session was persisted under its token")
            .expires_at = now - Duration::from_secs(ran_out);
        assert!(
            store.reclaimed_token_count() <= MAX_RECLAIMED_TOKENS,
            "case round {round}: the reclaimed record must stay within \
             {MAX_RECLAIMED_TOKENS} entries, holds {}",
            store.reclaimed_token_count()
        );
        if round == 0 {
            first = token.clone();
        }
        last = token;
    }
    // The last token minted was expired but not swept yet (nothing has stored a session
    // since), so one more mint reclaims it — and the record remembers it.
    let bucket = store.mint_rollout_bucket(now);
    store.start_session(
        "MyApp",
        "Prod",
        "MyProfile",
        resolved_triple(),
        None,
        None,
        bucket,
        now,
    );
    assert!(
        store.reclaimed_token_has_expired(&last, now),
        "case bounded record: the most recently reclaimed token must be the one kept"
    );
    assert!(
        !store.reclaimed_token_has_expired(&first, now),
        "case bounded record: past the cap the token that ran out of lifetime first is the \
         one forgotten"
    );
}

