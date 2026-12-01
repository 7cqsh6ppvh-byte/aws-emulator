// SPDX-License-Identifier: CC0-1.0

//! Which TOKEN a `GetWebIdentityToken` call asks for, and the members that choice may be
//! sent beside.
//!
//! RULE: `TokenType` chooses between the two tokens the operation vends — a request that
//! names none, or names `AWSIdentity`, is vended the JWT of the calling Amazon Web Services
//! identity — and the member combinations the model forbids are refused as validation
//! errors, vending nothing: `TokenType` may not be sent with `SubjectMode` or with `Scope`,
//! and a `JWT_SVID` request must name exactly one audience and no tags. A `JWT_SVID` speaks
//! for the WORKLOAD identity of the calling session, which only a role session assumed with
//! a workload identity context has, so a request for one is denied rather than answered with
//! a token of the calling principal.
//!
//! Every rule above is the member's own documentation
//! (`smithy_query(query="doc",shape="GetWebIdentityTokenRequest",member="TokenType")`), and
//! the value set it admits is `webIdentityTokenTypeType`
//! (`smithy_query(query="shape",shape="webIdentityTokenTypeType")`: `AWSIdentity`,
//! `JWT_SVID`).
//!
//! The rows differ along what the rule generalises over: which type is asked for (absent,
//! each value of the published set, and values outside it), which other member is sent
//! beside it (none, `SubjectMode`, `Scope`, `Tags`), and how many audiences the request
//! names. Every served row's token is verified against the key set the account's issuer
//! publishes, and every refused row is checked to have vended nothing at all.

use super::outbound_web_identity_token::{enable_federation, published_key_set};
use super::sts_sessions::{call, element, emulator_account, emulator_with_iam, LONG_TERM_KEY};

/// The operation under test.
const ACTION: &str = "GetWebIdentityToken";

/// The algorithm every row signs under: one of the two the operation admits
/// (`smithy_query(query="doc",shape="GetWebIdentityTokenRequest",member="SigningAlgorithm")`).
/// Held fixed, so each row varies only in the members this rule is about.
const ALGORITHM: &str = "RS256";

/// The two values `webIdentityTokenTypeType` admits, in the order the model declares them.
const AWS_IDENTITY_TOKEN_TYPE: &str = "AWSIdentity";
const JWT_SVID_TOKEN_TYPE: &str = "JWT_SVID";

/// The code AWS answers a value it will not accept with, on every protocol.
const VALIDATION_ERROR: &str = "ValidationError";

/// The code and status AWS answers an authorization refusal with.
const ACCESS_DENIED: &str = "AccessDenied";
const ACCESS_DENIED_STATUS: u16 = 403;

/// The status every refusal of a request's own VALUES carries.
const REFUSED_STATUS: u16 = 400;

/// What a row expects of its call.
enum Expected {
    /// Served, with the token carrying exactly these audiences and these tag claims.
    Served {
        audiences: Vec<&'static str>,
        tags: Vec<(&'static str, &'static str)>,
    },
    /// Refused with this status, this error code and this message, vending no token.
    Refused {
        status: u16,
        code: &'static str,
        message: String,
    },
}

/// One row: the members the call carries beside `SigningAlgorithm`, and what it expects.
struct Case {
    case: &'static str,
    members: Vec<(&'static str, String)>,
    expected: Expected,
}

/// One form parameter.
fn field(name: &'static str, value: &str) -> (&'static str, String) {
    (name, value.to_string())
}

/// The `Audience.member.N` parameters for `audiences`. The member's own `@length` is 1..10,
/// so every row here names at least one.
fn audience_members(audiences: &[&str]) -> Vec<(&'static str, String)> {
    /// The parameter names an audience list up to three entries long is sent under: the
    /// awsQuery spelling of a list member, which the suites of this crate share.
    const NAMES: [&str; 3] = [
        "Audience.member.1",
        "Audience.member.2",
        "Audience.member.3",
    ];
    audiences
        .iter()
        .enumerate()
        .map(|(index, audience)| field(NAMES[index], audience))
        .collect()
}

/// The `Tags.member.1` parameters for one tag.
fn one_tag(key: &str, value: &str) -> Vec<(&'static str, String)> {
    vec![
        field("Tags.member.1.Key", key),
        field("Tags.member.1.Value", value),
    ]
}

/// A request naming `audiences` and whatever `extra` members the row adds.
fn request(audiences: &[&str], extra: Vec<(&'static str, String)>) -> Vec<(&'static str, String)> {
    let mut members = vec![field("SigningAlgorithm", ALGORITHM)];
    members.extend(audience_members(audiences));
    members.extend(extra);
    members
}

/// The ARN of the caller every row calls as: the long-term key's own IAM user, which is the
/// identity an `AWSIdentity` token's `sub` claim carries.
fn caller_arn() -> String {
    format!("arn:aws:iam::{}:user/emulator", emulator_account())
}

#[tokio::test]
async fn the_token_type_chooses_which_token_is_vended_and_which_members_may_come_with_it() {
    let (router, _engine) = emulator_with_iam();
    let issuer = enable_federation(&router).await;
    let key_set = published_key_set(&router, &issuer).await;

    let rows: Vec<Case> = vec![
        Case {
            case: "no token type at all",
            members: request(&["https://relying.party/one"], vec![]),
            expected: Expected::Served {
                audiences: vec!["https://relying.party/one"],
                tags: vec![],
            },
        },
        Case {
            case: "the default type, stated",
            members: request(
                &["https://relying.party/one"],
                vec![field("TokenType", AWS_IDENTITY_TOKEN_TYPE)],
            ),
            expected: Expected::Served {
                audiences: vec!["https://relying.party/one"],
                tags: vec![],
            },
        },
        Case {
            case: "the default type, three audiences and a tag",
            members: request(&["https://a.example", "https://b.example", "https://c.example"], {
                let mut extra = vec![field("TokenType", AWS_IDENTITY_TOKEN_TYPE)];
                extra.extend(one_tag("team", "platform"));
                extra
            }),
            expected: Expected::Served {
                audiences: vec!["https://a.example", "https://b.example", "https://c.example"],
                tags: vec![("team", "platform")],
            },
        },
        Case {
            case: "a subject mode on its own, with no token type beside it",
            members: request(
                &["https://relying.party/one"],
                vec![field("SubjectMode", AWS_IDENTITY_TOKEN_TYPE)],
            ),
            expected: Expected::Served {
                audiences: vec!["https://relying.party/one"],
                tags: vec![],
            },
        },
        Case {
            case: "the default type beside a subject mode",
            members: request(
                &["https://relying.party/one"],
                vec![
                    field("TokenType", AWS_IDENTITY_TOKEN_TYPE),
                    field("SubjectMode", AWS_IDENTITY_TOKEN_TYPE),
                ],
            ),
            expected: Expected::Refused {
                status: REFUSED_STATUS,
                code: VALIDATION_ERROR,
                message: "TokenType must not be specified together with SubjectMode.".to_string(),
            },
        },
        Case {
            case: "a JWT-SVID beside the other subject mode",
            members: request(
                &["https://relying.party/one"],
                vec![
                    field("TokenType", JWT_SVID_TOKEN_TYPE),
                    field("SubjectMode", "OriginIdentity"),
                ],
            ),
            expected: Expected::Refused {
                status: REFUSED_STATUS,
                code: VALIDATION_ERROR,
                message: "TokenType must not be specified together with SubjectMode.".to_string(),
            },
        },
        Case {
            case: "the default type beside a scope",
            members: request(
                &["https://relying.party/one"],
                vec![
                    field("TokenType", AWS_IDENTITY_TOKEN_TYPE),
                    field("Scope", "payments.read"),
                ],
            ),
            expected: Expected::Refused {
                status: REFUSED_STATUS,
                code: VALIDATION_ERROR,
                message: "TokenType must not be specified together with Scope.".to_string(),
            },
        },
        Case {
            case: "a JWT-SVID beside a scope",
            members: request(
                &["https://relying.party/one"],
                vec![
                    field("TokenType", JWT_SVID_TOKEN_TYPE),
                    field("Scope", "payments.read payments.write"),
                ],
            ),
            expected: Expected::Refused {
                status: REFUSED_STATUS,
                code: VALIDATION_ERROR,
                message: "TokenType must not be specified together with Scope.".to_string(),
            },
        },
        Case {
            case: "a JWT-SVID naming two audiences",
            members: request(
                &["https://a.example", "https://b.example"],
                vec![field("TokenType", JWT_SVID_TOKEN_TYPE)],
            ),
            expected: Expected::Refused {
                status: REFUSED_STATUS,
                code: VALIDATION_ERROR,
                message: format!(
                    "A TokenType of {JWT_SVID_TOKEN_TYPE} requires exactly one audience."
                ),
            },
        },
        Case {
            case: "a JWT-SVID naming one audience and a tag",
            members: request(&["https://a.example"], {
                let mut extra = vec![field("TokenType", JWT_SVID_TOKEN_TYPE)];
                extra.extend(one_tag("team", "platform"));
                extra
            }),
            expected: Expected::Refused {
                status: REFUSED_STATUS,
                code: VALIDATION_ERROR,
                message: format!(
                    "Tags must not be specified with a TokenType of {JWT_SVID_TOKEN_TYPE}."
                ),
            },
        },
        Case {
            case: "a JWT-SVID a long-term key asked for",
            members: request(
                &["https://a.example"],
                vec![field("TokenType", JWT_SVID_TOKEN_TYPE)],
            ),
            expected: Expected::Refused {
                status: ACCESS_DENIED_STATUS,
                code: ACCESS_DENIED,
                message: format!(
                    "A TokenType of {JWT_SVID_TOKEN_TYPE} requires temporary credentials for \
                     a role session that has a workload identity."
                ),
            },
        },
    ];

    for Case {
        case,
        members,
        expected,
    } in rows
    {
        let (status, body) = call(&router, LONG_TERM_KEY, ACTION, &members).await;
        match expected {
            Expected::Served { audiences, tags } => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected 200, got {status} {body}"
                );
                let token = element(&body, "WebIdentityToken")
                    .unwrap_or_else(|| panic!("case {case:?}: no token in {body}"));
                let verified = service_common::jwt::verify(&token, &key_set)
                    .unwrap_or_else(|defect| {
                        panic!(
                            "case {case:?}: the token does not verify against the published \
                             key set: {defect}"
                        )
                    });
                assert_eq!(
                    verified.claim_str("sub"),
                    Some(caller_arn().as_str()),
                    "case {case:?}: expected the calling identity's own ARN, got {:?}",
                    verified.claim_str("sub")
                );
                assert_eq!(
                    verified.audiences(),
                    audiences,
                    "case {case:?}: expected the audiences the request named, got {:?}",
                    verified.audiences()
                );
                for (key, value) in &tags {
                    assert_eq!(
                        verified.claim_str(key),
                        Some(*value),
                        "case {case:?}: expected the tag {key:?} as a custom claim, got {:?}",
                        verified.claim_str(key)
                    );
                }
                // A token asked for by type carries neither of the two claims the members
                // it is mutually exclusive with would add.
                assert_eq!(
                    verified.claim_str("subject_mode"),
                    None,
                    "case {case:?}: expected no subject_mode claim, got {:?}",
                    verified.claims
                );
                assert_eq!(
                    verified.claim_str("scope"),
                    None,
                    "case {case:?}: expected no scope claim, got {:?}",
                    verified.claims
                );
            }
            Expected::Refused {
                status: expected_status,
                code,
                message,
            } => {
                assert_eq!(
                    (status, element(&body, "Code").as_deref()),
                    (expected_status, Some(code)),
                    "case {case:?}: expected {expected_status} {code}, got {status} {body}"
                );
                assert_eq!(
                    element(&body, "Message").as_deref(),
                    Some(message.as_str()),
                    "case {case:?}: expected the sentence of its class, got {body}"
                );
                assert_eq!(
                    element(&body, "WebIdentityToken"),
                    None,
                    "case {case:?}: a refused request was vended a token: {body}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_token_type_outside_the_published_value_set_is_refused_at_the_boundary() {
    let (router, _engine) = emulator_with_iam();
    enable_federation(&router).await;

    // The rows differ along HOW the value misses the set: another word, either value in the
    // wrong case, and one spelled with the separator the other value uses.
    let rows = [
        "a value the set does not hold",
        "the default value lowercased",
        "the SVID value lowercased",
        "the SVID value hyphenated",
    ]
    .into_iter()
    .zip(["WorkloadIdentity", "awsidentity", "jwt_svid", "JWT-SVID"]);

    for (case, value) in rows {
        let members = request(
            &["https://relying.party/one"],
            vec![field("TokenType", value)],
        );
        let (status, body) = call(&router, LONG_TERM_KEY, ACTION, &members).await;
        assert_eq!(
            (status, element(&body, "Code").as_deref()),
            (REFUSED_STATUS, Some(VALIDATION_ERROR)),
            "case {case:?}: expected {REFUSED_STATUS} {VALIDATION_ERROR}, got {status} {body}"
        );
        let message = element(&body, "Message").unwrap_or_default();
        assert!(
            message.contains("'tokenType'") && message.contains("enum value set"),
            "case {case:?}: expected a clause naming the member and its value set, got {message:?}"
        );
        assert_eq!(
            element(&body, "WebIdentityToken"),
            None,
            "case {case:?}: a refused request was vended a token: {body}"
        );
    }
}

#[tokio::test]
async fn a_jwt_svid_is_denied_whatever_the_accounts_outbound_federation_holds() {
    // The identity a JWT-SVID speaks for is the calling SESSION's, so the denial is decided
    // before the account's entitlement to vend tokens at all: the rows differ along whether
    // the account has outbound web identity federation on.
    for enabled in [false, true] {
        let case = format!("outbound federation enabled: {enabled}");
        let (router, _engine) = emulator_with_iam();
        if enabled {
            enable_federation(&router).await;
        }
        let members = request(
            &["https://a.example"],
            vec![field("TokenType", JWT_SVID_TOKEN_TYPE)],
        );
        let (status, body) = call(&router, LONG_TERM_KEY, ACTION, &members).await;
        assert_eq!(
            (status, element(&body, "Code").as_deref()),
            (ACCESS_DENIED_STATUS, Some(ACCESS_DENIED)),
            "case {case:?}: expected {ACCESS_DENIED_STATUS} {ACCESS_DENIED}, got {status} {body}"
        );
        assert_eq!(
            element(&body, "WebIdentityToken"),
            None,
            "case {case:?}: a denied request was vended a token: {body}"
        );
    }
}
