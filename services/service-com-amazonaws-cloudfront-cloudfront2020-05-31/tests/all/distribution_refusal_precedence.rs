// SPDX-License-Identifier: CC0-1.0

//! WHICH refusal a submitted `DistributionConfig` carrying several faults is answered with,
//! end to end over HTTP.
//!
//! RULE: a member the document STATES is judged before a member it does not — every value the
//! configuration carries is weighed against the domain CloudFront documents for the member
//! that carried it, and only a configuration whose stated members are all inside their domains
//! is asked for a member it left out. The one member of a `DistributionConfig` the SERVICE
//! demands rather than the model is the deprecated cache key of a cache behaviour that
//! attaches no cache policy: "a `DefaultCacheBehavior` must include either a `CachePolicyId`
//! or `ForwardedValues`"
//! (`smithy_query(query="shape",shape="DefaultCacheBehavior")`), whose absence is refused
//! "The parameter `<member>` is required." So a configuration whose `Comment` is past the 128
//! characters the member documents ("the comment cannot be longer than 128 characters",
//! `smithy_query(query="doc",shape="DistributionConfig",member="Comment")`) AND whose default
//! cache behaviour states neither a cache policy nor that cache key is refused for the
//! COMMENT — `InvalidArgument` (HTTP 400), "The parameter Comment is too big." — and a
//! configuration whose stated members are all admissible is the one refused for the absent
//! cache-key member.
//!
//! The rows span what the rule generalises over: WHICH stated member is outside its domain
//! (the `Comment`, the `CacheTagConfig` header name, an origin custom header, the default root
//! object — three `InvalidArgument` sentences and one `InvalidDefaultRootObject`), and WHICH
//! cache-key member the behaviour left out (both of them, the cache key alone, the minimum
//! alone), beside the rows where every stated member is inside its domain, which are the ones
//! that earn the absent-member refusal or are stored. Every refusal is asserted to have left
//! nothing behind, and every rule is asserted on the CREATE and the UPDATE alike, because each
//! is about the configuration rather than about the call carrying one.
//!
//! The wire harness is [`crate::distribution_lifecycle`]'s, reused rather than copied.

use crate::distribution_lifecycle::{
    create_distribution, emulator, get_distribution, list_distributions, update_distribution,
    Answer, API_VERSION,
};
use crate::response_headers_policy_lifecycle::escape;

/// The longest comment a distribution's configuration carries, from the member's own
/// documentation ("the comment cannot be longer than 128 characters").
const MAX_COMMENT: usize = 128;

/// The AWS-managed cache policy `Managed-CachingOptimized`, named by the id CloudFront
/// publishes for it: the cache key a behaviour states INSTEAD of the deprecated group.
const CACHE_POLICY: &str = "<CachePolicyId>658327ea-f89d-4fab-a63d-7e88639e58f6</CachePolicyId>";

/// The deprecated `ForwardedValues` cache key, with no TTL of its own.
const FORWARDED_VALUES: &str = "<ForwardedValues><QueryString>false</QueryString>\
     <Cookies><Forward>none</Forward></Cookies></ForwardedValues>";

/// The deprecated minimum the group above travels with.
const MIN_TTL: &str = "<MinTTL>0</MinTTL>";

/// The sentence a behaviour that states no cache key at all is refused with: the minimum is
/// the member the service names first.
const MIN_TTL_REQUIRED: &str = "The parameter MinTTL is required.";

/// The sentence a behaviour that states the minimum and no cache key is refused with.
const FORWARDED_VALUES_REQUIRED: &str = "The parameter ForwardedValues is required.";

/// The sentence a `Comment` past the documented bound is refused with, whatever else the
/// configuration carries.
const COMMENT_TOO_BIG: &str = "The parameter Comment is too big.";

/// One configuration a row submits.
#[derive(Debug, Clone)]
struct Document {
    /// `DistributionConfig$Comment`.
    comment: String,
    /// `DistributionConfig$DefaultRootObject`, where the row states the member.
    default_root_object: Option<&'static str>,
    /// `DistributionConfig$CacheTagConfig$HeaderName`, where the row states the member.
    cache_tag_header: Option<&'static str>,
    /// `Origins$Items$Origin$CustomHeaders$Items`, as `(HeaderName, HeaderValue)` pairs.
    custom_headers: Vec<(&'static str, &'static str)>,
    /// The cache-key members the DEFAULT cache behaviour states, after
    /// `ViewerProtocolPolicy`.
    cache_key: &'static str,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            comment: "refusal precedence".to_string(),
            default_root_object: None,
            cache_tag_header: None,
            custom_headers: Vec::new(),
            cache_key: CACHE_POLICY,
        }
    }
}

impl Document {
    /// The `DistributionConfig` XML a client sends for this document under `reference`.
    fn xml(&self, reference: &str) -> String {
        let mut out = format!(
            "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
             <CallerReference>{reference}</CallerReference>"
        );
        if let Some(object) = self.default_root_object {
            out.push_str(&format!(
                "<DefaultRootObject>{}</DefaultRootObject>",
                escape(object)
            ));
        }
        out.push_str(
            "<Origins><Quantity>1</Quantity><Items>\
             <Origin><Id>primary</Id><DomainName>primary.example.com</DomainName>",
        );
        if !self.custom_headers.is_empty() {
            out.push_str(&format!(
                "<CustomHeaders><Quantity>{}</Quantity><Items>",
                self.custom_headers.len()
            ));
            for (name, value) in &self.custom_headers {
                out.push_str(&format!(
                    "<OriginCustomHeader><HeaderName>{}</HeaderName>\
                     <HeaderValue>{}</HeaderValue></OriginCustomHeader>",
                    escape(name),
                    escape(value)
                ));
            }
            out.push_str("</Items></CustomHeaders>");
        }
        out.push_str(
            "<CustomOriginConfig><HTTPPort>80</HTTPPort><HTTPSPort>443</HTTPSPort>\
             <OriginProtocolPolicy>https-only</OriginProtocolPolicy>\
             </CustomOriginConfig></Origin></Items></Origins>\
             <DefaultCacheBehavior><TargetOriginId>primary</TargetOriginId>\
             <ViewerProtocolPolicy>redirect-to-https</ViewerProtocolPolicy>",
        );
        out.push_str(self.cache_key);
        out.push_str("</DefaultCacheBehavior>");
        out.push_str(&format!("<Comment>{}</Comment>", escape(&self.comment)));
        out.push_str("<PriceClass>PriceClass_All</PriceClass><Enabled>false</Enabled>");
        if let Some(header_name) = self.cache_tag_header {
            out.push_str(&format!(
                "<CacheTagConfig><HeaderName>{}</HeaderName></CacheTagConfig>",
                escape(header_name)
            ));
        }
        out.push_str("</DistributionConfig>");
        out
    }
}

/// What the emulator has to answer a row with.
#[derive(Debug, Clone)]
enum Expect {
    /// The configuration is stored.
    Accepted,
    /// The configuration is refused with this error code and this sentence.
    Refused(&'static str, String),
}

/// One row: a document, and the refusal it earns.
struct Case {
    case: String,
    document: Document,
    expect: Expect,
}

/// The code every refusal of a member's VALUE here travels under, and the status the model
/// gives it (`smithy_query(query="operation",operation="CreateDistribution")` ->
/// `InvalidArgument`, httpError 400).
const INVALID_ARGUMENT: &str = "InvalidArgument";

/// The code a default root object naming no object travels under, from the same operation's
/// declared errors (`InvalidDefaultRootObject`, httpError 400).
const INVALID_DEFAULT_ROOT_OBJECT: &str = "InvalidDefaultRootObject";

/// The sentence a default root object carrying a character outside the set the service
/// enumerates is refused with — the set is in the sentence itself.
const DEFAULT_ROOT_OBJECT_CHARACTERS: &str =
    "The parameter DefaultRootObject can only contain these characters: [a-zA-Z0-9_-.*$/~\"'&]";

/// Every row the precedence rule is asserted over.
fn cases() -> Vec<Case> {
    // The cache keys a behaviour states, and the member the service demands of each when every
    // stated member of the configuration is inside its domain.
    let keys: [(&str, &'static str, Option<&'static str>); 4] = [
        ("stating no cache key at all", "", Some(MIN_TTL_REQUIRED)),
        (
            "stating the deprecated minimum alone",
            MIN_TTL,
            Some(FORWARDED_VALUES_REQUIRED),
        ),
        (
            "stating the deprecated cache key without its minimum",
            FORWARDED_VALUES,
            Some(MIN_TTL_REQUIRED),
        ),
        ("attaching a cache policy", CACHE_POLICY, None),
    ];

    let mut cases = Vec::new();
    for (key_case, cache_key, absent) in keys {
        // A comment past the bound is what the configuration is refused for, whichever
        // cache-key member the behaviour left out.
        cases.push(Case {
            case: format!("a comment one character past the maximum, on a behaviour {key_case}"),
            document: Document {
                comment: "c".repeat(MAX_COMMENT + 1),
                cache_key,
                ..Document::default()
            },
            expect: Expect::Refused(INVALID_ARGUMENT, COMMENT_TOO_BIG.to_string()),
        });
        cases.push(Case {
            case: format!("a comment far past the maximum, on a behaviour {key_case}"),
            document: Document {
                comment: "c".repeat(MAX_COMMENT * 4),
                cache_key,
                ..Document::default()
            },
            expect: Expect::Refused(INVALID_ARGUMENT, COMMENT_TOO_BIG.to_string()),
        });
        // The other members whose own value the service bounds: a cache tag header name that
        // is no HTTP token, an origin custom header CloudFront reserves, and a default root
        // object carrying a character the set it enumerates does not.
        cases.push(Case {
            case: format!("a cache tag header name outside the token set, on a behaviour {key_case}"),
            document: Document {
                cache_tag_header: Some("X-Cache Tags"),
                cache_key,
                ..Document::default()
            },
            expect: Expect::Refused(
                INVALID_ARGUMENT,
                "The parameter CacheTagConfig:headerName contains X-Cache Tags that has \
                 illegal characters."
                    .to_string(),
            ),
        });
        cases.push(Case {
            case: format!("an origin custom header CloudFront reserves, on a behaviour {key_case}"),
            document: Document {
                custom_headers: vec![("Via", "proxy")],
                cache_key,
                ..Document::default()
            },
            expect: Expect::Refused(
                INVALID_ARGUMENT,
                "The parameter HeaderName : Via is not allowed.".to_string(),
            ),
        });
        cases.push(Case {
            case: format!("a default root object outside its character set, on a behaviour {key_case}"),
            document: Document {
                default_root_object: Some("index page.html"),
                cache_key,
                ..Document::default()
            },
            expect: Expect::Refused(
                INVALID_DEFAULT_ROOT_OBJECT,
                DEFAULT_ROOT_OBJECT_CHARACTERS.to_string(),
            ),
        });
        // Every stated member inside its domain: the absent cache-key member is what the
        // service then demands, and a behaviour that left none out is stored.
        cases.push(Case {
            case: format!("a comment at the maximum, on a behaviour {key_case}"),
            document: Document {
                comment: "c".repeat(MAX_COMMENT),
                cache_key,
                ..Document::default()
            },
            expect: match absent {
                Some(message) => Expect::Refused(INVALID_ARGUMENT, message.to_string()),
                None => Expect::Accepted,
            },
        });
    }
    cases.push(Case {
        case: "every stated member inside its domain, with the deprecated cache key complete"
            .to_string(),
        document: Document {
            comment: "c".repeat(MAX_COMMENT),
            cache_tag_header: Some("X-Cache-Tags"),
            custom_headers: vec![("X-Tenant", "acme")],
            default_root_object: Some("index.html"),
            cache_key: "<ForwardedValues><QueryString>false</QueryString>\
                        <Cookies><Forward>none</Forward></Cookies></ForwardedValues>\
                        <MinTTL>0</MinTTL>",
        },
        expect: Expect::Accepted,
    });
    cases
}

/// Assert that `answer` is what `expect` says, and that a refusal announced no resource.
fn assert_answer(case: &str, answer: &Answer, expect: &Expect, context: &str, success: u16) {
    match expect {
        Expect::Accepted => assert_eq!(
            answer.status, success,
            "case {case} ({context}): expected the configuration to be stored, got {} with {}",
            answer.status, answer.raw
        ),
        Expect::Refused(code, message) => {
            assert_eq!(
                answer.status, 400,
                "case {case} ({context}): expected HTTP 400, got {} with {}",
                answer.status, answer.raw
            );
            assert_eq!(
                answer.error_code(),
                *code,
                "case {case} ({context}): expected {code}, got {:?} in {}",
                answer.error_code(),
                answer.raw
            );
            let answered = answer.root().find_text("Message").unwrap_or_default();
            assert_eq!(
                answered, message,
                "case {case} ({context}): expected the message {message:?}, got {answered:?}"
            );
            assert_eq!(
                answer.header("location"),
                "",
                "case {case} ({context}): expected no Location header on a refusal, got {:?}",
                answer.header("location")
            );
        }
    }
}

/// How many distributions the account holds.
async fn stored_count(router: &smithy_server_runtime::MultiServiceRouter) -> usize {
    list_distributions(router, "")
        .await
        .root()
        .find_text("Quantity")
        .unwrap_or_default()
        .parse()
        .unwrap_or_default()
}

/// A create reports the refusal the members it was GIVEN earn, and asks for a member it was
/// not given only where every given one is admissible.
#[tokio::test]
async fn a_create_judges_a_stated_member_before_it_demands_an_absent_one() {
    let router = emulator();
    let mut stored = 0usize;

    for (index, case) in cases().into_iter().enumerate() {
        let reference = format!("refusal-precedence-{index}");
        let answer = create_distribution(&router, &case.document.xml(&reference)).await;
        assert_answer(&case.case, &answer, &case.expect, "CreateDistribution", 201);

        if matches!(case.expect, Expect::Accepted) {
            stored += 1;
            // The configuration the create stored is the one a later read answers with, so an
            // admitted document really is persisted.
            let id = answer.root().text_at("Id").unwrap_or_default().to_string();
            let read = get_distribution(&router, &id).await;
            assert_eq!(
                read.status, 200,
                "case {}: expected the stored distribution to be readable, got {} with {}",
                case.case, read.status, read.raw
            );
            let comment = read
                .root()
                .at("DistributionConfig")
                .and_then(|config| config.text_at("Comment"))
                .unwrap_or_default();
            assert_eq!(
                comment, case.document.comment,
                "case {}: expected the submitted Comment, got {comment:?} in {}",
                case.case, read.raw
            );
        }

        // A refused create claims nothing: the account holds exactly the distributions its
        // admitted documents created.
        let count = stored_count(&router).await;
        assert_eq!(
            count, stored,
            "case {}: expected the account to hold {stored} distributions, got {count}",
            case.case
        );
    }
}

/// The same precedence on the UPDATE path: the rule is about the configuration submitted, so
/// the refusal a create answers is the one an update answers, and it leaves the stored
/// configuration and its version exactly as they were.
#[tokio::test]
async fn an_update_judges_a_stated_member_before_it_demands_an_absent_one() {
    let router = emulator();
    let reference = "refusal-precedence-update-subject";
    let created = create_distribution(&router, &Document::default().xml(reference)).await;
    assert_eq!(
        created.status, 201,
        "case the subject: expected HTTP 201, got {} with {}",
        created.status, created.raw
    );
    let id = created.root().text_at("Id").unwrap_or_default().to_string();
    let mut etag = created.header("etag").to_string();

    for case in cases() {
        // An update submits the configuration whole under the distribution's OWN caller
        // reference, which no update may rename.
        let document = case.document.xml(reference);
        let answer = update_distribution(&router, &id, &document, Some(&etag)).await;
        assert_answer(&case.case, &answer, &case.expect, "UpdateDistribution", 200);
        if matches!(case.expect, Expect::Accepted) {
            etag = answer.header("etag").to_string();
            // An admitted update really REPLACED the stored configuration: the comment a
            // later read answers with is the one this row submitted.
            let read = get_distribution(&router, &id).await;
            let comment = read
                .root()
                .at("DistributionConfig")
                .and_then(|config| config.text_at("Comment"))
                .unwrap_or_default();
            assert_eq!(
                comment, case.document.comment,
                "case {}: expected the update's Comment to be stored, got {comment:?} in {}",
                case.case, read.raw
            );
            continue;
        }
        let read = get_distribution(&router, &id).await;
        assert_eq!(
            read.header("etag"),
            etag,
            "case {}: expected the refused update to leave the version at {etag:?}, got {:?}",
            case.case,
            read.header("etag")
        );
    }
}
