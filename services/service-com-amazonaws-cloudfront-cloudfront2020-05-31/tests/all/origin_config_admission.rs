// SPDX-License-Identifier: CC0-1.0

//! What a submitted `DistributionConfig`'s ORIGINS and ORIGIN GROUPS are admitted by, end to
//! end over HTTP.
//!
//! RULE 1: an origin's two timeouts each document the seconds they admit —
//! `CustomOriginConfig$OriginReadTimeout` and `S3OriginConfig$OriginReadTimeout` are "how long,
//! in seconds, CloudFront waits for a response from the origin … the minimum timeout is 1
//! second, the maximum is 120 seconds", and `CustomOriginConfig$OriginKeepaliveTimeout` is "how
//! long, in seconds, CloudFront persists its connection to the origin … the minimum timeout is
//! 1 second, the maximum is 120 seconds"
//! (`smithy_query(query="doc",shape="CustomOriginConfig",member="OriginReadTimeout")` and the
//! same query for `OriginKeepaliveTimeout` and for `S3OriginConfig`). A value outside that
//! range is a timeout no origin could be reached under, so the configuration is refused with
//! the error the model declares for that member — `InvalidOriginReadTimeout` and
//! `InvalidOriginKeepaliveTimeout`, both HTTP 400
//! (`smithy_query(query="shape",shape="InvalidOriginReadTimeout,InvalidOriginKeepaliveTimeout")`)
//! — and nothing is stored.
//!
//! RULE 2: `OriginGroupFailoverCriteria$StatusCodes` are the statuses that "when returned from
//! the primary origin, will trigger CloudFront to failover to the second origin", and the
//! service fails over on one published set of them. A criteria naming any other status
//! describes a failover that could never happen, so the configuration is refused with
//! `InvalidArgument` (HTTP 400) naming the statuses the request stated that are not failover
//! statuses, beside the ones that are.
//!
//! RULE 3: `OriginCustomHeader$HeaderName` is "the name of a header that you want CloudFront to
//! send to your origin", and one origin's `CustomHeaders` may name neither a header the service
//! keeps for itself — the published catalogue, and the `X-Amz-` namespace every header AWS
//! sends for itself is written under — nor the same header twice, since a header is sent with
//! one value. Two DIFFERENT origins may each name the same header: each origin states the
//! headers CloudFront adds to the requests it sends to THAT origin.
//!
//! The rows span what each rule generalises over: both published bounds of each timeout, the
//! documented default between them and values one step past each bound, each timeout on every
//! kind of origin configuration that carries it — a custom origin, an S3 bucket and a VPC
//! origin — a bad value on the first origin and on the second, and the negative values no span
//! is (for a CUSTOM origin a negative duration is answered by the span rule every duration
//! member of the document shares, which `distribution_duration_members.rs` states); every status
//! the failover set admits — including ones no report cited — beside statuses outside it, one at
//! a time, beside a legal one, and several at once; and a reserved header named in the case the
//! catalogue writes it and in another case, a namespaced one, a repeated name in two spellings,
//! and the same name on two origins. Every rule is asserted on the CREATE and on the UPDATE,
//! because each is about the configuration rather than about the call carrying one, and every
//! refusal is asserted to have left the account exactly as it was.

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{
    create_distribution, emulator, get_distribution, list_distributions, update_distribution,
    Answer, API_VERSION,
};

/// The AWS-managed cache policy `Managed-CachingOptimized`, named by the id CloudFront
/// publishes for it: the cache key every behaviour below states, so no row is refused for the
/// deprecated cache-key members it does not carry.
const MANAGED_CACHE_POLICY: &str = "658327ea-f89d-4fab-a63d-7e88639e58f6";

/// The statuses CloudFront fails an origin group over, as its refusal of any other lists them.
const FAILOVER_STATUSES: [i32; 9] = [400, 403, 404, 416, 429, 500, 502, 503, 504];

/// One origin a row's configuration carries.
#[derive(Debug, Clone)]
struct Origin {
    id: &'static str,
    /// `CustomOriginConfig$OriginReadTimeout` / `S3OriginConfig$OriginReadTimeout`, where the
    /// row states it.
    read_timeout: Option<i64>,
    /// `CustomOriginConfig$OriginKeepaliveTimeout`, where the row states it.
    keepalive_timeout: Option<i64>,
    /// `CustomHeaders$Items`, as `(HeaderName, HeaderValue)` pairs.
    headers: Vec<(String, String)>,
    /// WHICH kind of origin configuration carries the timeouts: the read timeout is a member of
    /// all three, the keep-alive timeout of two of them.
    kind: Kind,
}

/// The kind of origin configuration a row's origin states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `CustomOriginConfig` — any origin that is not an Amazon S3 bucket.
    Custom,
    /// `S3OriginConfig` — an Amazon S3 bucket, which carries the read timeout alone.
    S3,
    /// `VpcOriginConfig` — a VPC origin, which carries both timeouts.
    Vpc,
}

impl Origin {
    /// A custom origin stating neither timeout and no custom header.
    fn custom(id: &'static str) -> Self {
        Self {
            id,
            read_timeout: None,
            keepalive_timeout: None,
            headers: Vec::new(),
            kind: Kind::Custom,
        }
    }

    /// The same origin, naming `headers` as the headers CloudFront adds to its requests.
    fn naming(id: &'static str, headers: &[(&str, &str)]) -> Self {
        Self {
            headers: headers
                .iter()
                .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
                .collect(),
            ..Self::custom(id)
        }
    }

    /// The `Origin` element this origin travels as.
    fn xml(&self) -> String {
        let headers = if self.headers.is_empty() {
            String::new()
        } else {
            let items: String = self
                .headers
                .iter()
                .map(|(name, value)| {
                    format!(
                        "<OriginCustomHeader><HeaderName>{name}</HeaderName>\
                         <HeaderValue>{value}</HeaderValue></OriginCustomHeader>"
                    )
                })
                .collect();
            format!(
                "<CustomHeaders><Quantity>{}</Quantity><Items>{items}</Items></CustomHeaders>",
                self.headers.len()
            )
        };
        let read = self
            .read_timeout
            .map(|seconds| format!("<OriginReadTimeout>{seconds}</OriginReadTimeout>"))
            .unwrap_or_default();
        let keepalive = self
            .keepalive_timeout
            .map(|seconds| format!("<OriginKeepaliveTimeout>{seconds}</OriginKeepaliveTimeout>"))
            .unwrap_or_default();
        let config = match self.kind {
            Kind::S3 => format!(
                "<S3OriginConfig><OriginAccessIdentity></OriginAccessIdentity>{read}\
                 </S3OriginConfig>"
            ),
            // `VpcOriginConfig$VpcOriginId` is required; the rule under test is about the
            // timeouts the member carries, which the service reads whatever the id names.
            Kind::Vpc => format!(
                "<VpcOriginConfig><VpcOriginId>vo_timeouts</VpcOriginId>{read}{keepalive}\
                 </VpcOriginConfig>"
            ),
            Kind::Custom => format!(
                "<CustomOriginConfig><HTTPPort>80</HTTPPort><HTTPSPort>443</HTTPSPort>\
                 <OriginProtocolPolicy>https-only</OriginProtocolPolicy>{read}{keepalive}\
                 </CustomOriginConfig>"
            ),
        };
        format!(
            "<Origin><Id>{id}</Id><DomainName>{id}.example.com</DomainName>{headers}{config}\
             </Origin>",
            id = self.id
        )
    }
}

/// One whole document a row submits: its origins, and the statuses the one origin group it
/// carries fails over on, where the row carries a group at all.
#[derive(Debug, Clone)]
struct Document {
    origins: Vec<Origin>,
    failover: Option<Vec<i32>>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            origins: vec![Origin::custom("primary")],
            failover: None,
        }
    }
}

impl Document {
    /// The `DistributionConfig` document this row submits under `reference`.
    fn xml(&self, reference: &str) -> String {
        let origins: String = self.origins.iter().map(Origin::xml).collect();
        let groups = match &self.failover {
            None => String::new(),
            Some(statuses) => {
                let codes: String = statuses
                    .iter()
                    .map(|status| format!("<StatusCode>{status}</StatusCode>"))
                    .collect();
                // `OriginGroupMemberList` carries exactly two members, so the group fails over
                // between the document's first two origins.
                let members: String = self
                    .origins
                    .iter()
                    .take(2)
                    .map(|origin| {
                        format!(
                            "<OriginGroupMember><OriginId>{}</OriginId></OriginGroupMember>",
                            origin.id
                        )
                    })
                    .collect();
                format!(
                    "<OriginGroups><Quantity>1</Quantity><Items><OriginGroup>\
                     <Id>failover</Id><FailoverCriteria><StatusCodes><Quantity>{}</Quantity>\
                     <Items>{codes}</Items></StatusCodes></FailoverCriteria>\
                     <Members><Quantity>2</Quantity><Items>{members}</Items></Members>\
                     </OriginGroup></Items></OriginGroups>",
                    statuses.len()
                )
            }
        };
        format!(
            "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
             <CallerReference>{reference}</CallerReference>\
             <Origins><Quantity>{count}</Quantity><Items>{origins}</Items></Origins>{groups}\
             <DefaultCacheBehavior><TargetOriginId>{target}</TargetOriginId>\
             <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
             <CachePolicyId>{MANAGED_CACHE_POLICY}</CachePolicyId>\
             </DefaultCacheBehavior>\
             <Comment>origin config admission</Comment>\
             <PriceClass>PriceClass_All</PriceClass>\
             <Enabled>true</Enabled>\
             </DistributionConfig>",
            count = self.origins.len(),
            target = self.origins[0].id,
        )
    }
}

/// What the emulator has to answer a row with.
#[derive(Debug, Clone)]
enum Expect {
    /// The configuration is stored.
    Accepted,
    /// The configuration is refused with this code and sentence, at HTTP 400 — the status the
    /// model gives each of the three errors these rules raise.
    Refused { code: &'static str, message: String },
}

/// One row: a case name, the document it submits and what the emulator has to answer it with.
struct Case {
    case: String,
    document: Document,
    expect: Expect,
}

/// The sentence an origin timeout outside the seconds its member admits is refused with, and
/// the error code it travels under.
fn timeout_refused(member: &'static str) -> Expect {
    Expect::Refused {
        code: if member == "originReadTimeout" {
            "InvalidOriginReadTimeout"
        } else {
            "InvalidOriginKeepaliveTimeout"
        },
        message: format!("Your request of setting {member} is not within the valid range."),
    }
}

/// The refusal an origin group's failover criteria naming `rejected` earns.
fn status_refused(rejected: &[i32]) -> Expect {
    let list = |codes: &[i32]| {
        codes
            .iter()
            .map(i32::to_string)
            .collect::<Vec<String>>()
            .join(", ")
    };
    Expect::Refused {
        code: "InvalidArgument",
        message: format!(
            "The parameter StatusCodes cannot include [{}] status codes for an origin group. \
             Valid status codes are the following: [{}].",
            list(rejected),
            list(&FAILOVER_STATUSES)
        ),
    }
}

/// How a document states a given number of seconds for ONE of the two timeouts.
type StateTimeout = fn(&mut Origin, i64);

/// RULE 1's rows.
fn timeout_cases() -> Vec<Case> {
    let mut cases = Vec::new();
    // `(the member's own name, how a document states that many seconds for it)`.
    let members: [(&'static str, StateTimeout); 2] = [
        ("originReadTimeout", |origin, seconds| {
            origin.read_timeout = Some(seconds);
        }),
        ("originKeepaliveTimeout", |origin, seconds| {
            origin.keepalive_timeout = Some(seconds);
        }),
    ];
    for (member, state) in members {
        // Inside the range: both published bounds, and two values between them — one of which
        // is the value the member documents as its default.
        for seconds in [1, 5, 30, 120] {
            let mut origin = Origin::custom("primary");
            state(&mut origin, seconds);
            cases.push(Case {
                case: format!("{member} at {seconds} seconds, inside the range"),
                document: Document {
                    origins: vec![origin],
                    ..Document::default()
                },
                expect: Expect::Accepted,
            });
        }
        // Outside it: one step past each published bound, and a value far past the maximum.
        for seconds in [0, 121, 3_600] {
            let mut origin = Origin::custom("primary");
            state(&mut origin, seconds);
            cases.push(Case {
                case: format!("{member} at {seconds} seconds, outside the range"),
                document: Document {
                    origins: vec![origin],
                    ..Document::default()
                },
                expect: timeout_refused(member),
            });
        }
        // The same value outside the range on the SECOND origin, so no origin of a document is
        // admitted under a rule another one is not.
        let mut second = Origin::custom("secondary");
        state(&mut second, 121);
        cases.push(Case {
            case: format!("{member} outside the range on the second origin"),
            document: Document {
                origins: vec![Origin::custom("primary"), second],
                ..Document::default()
            },
            expect: timeout_refused(member),
        });
    }
    // The same members on the other two kinds of origin configuration: the read timeout of an
    // S3 origin and both timeouts of a VPC origin are documented in the same words, so the same
    // bounds hold for them — including the NEGATIVE value, which no span is.
    for (kind, member, state) in [
        (Kind::S3, "originReadTimeout", members[0].1),
        (Kind::Vpc, "originReadTimeout", members[0].1),
        (Kind::Vpc, "originKeepaliveTimeout", members[1].1),
    ] {
        for (seconds, refused) in [(120, false), (121, true), (0, true), (-1, true), (-3_600, true)]
        {
            let mut origin = Origin {
                kind,
                ..Origin::custom("primary")
            };
            state(&mut origin, seconds);
            cases.push(Case {
                case: format!("a {kind:?} origin's {member} at {seconds} seconds"),
                document: Document {
                    origins: vec![origin],
                    ..Document::default()
                },
                expect: if refused {
                    timeout_refused(member)
                } else {
                    Expect::Accepted
                },
            });
        }
    }
    cases
}

/// RULE 2's rows.
fn failover_status_cases() -> Vec<Case> {
    let origins = || vec![Origin::custom("primary"), Origin::custom("secondary")];
    let mut cases = Vec::new();
    for status in FAILOVER_STATUSES {
        cases.push(Case {
            case: format!("an origin group failing over on {status}"),
            document: Document {
                origins: origins(),
                failover: Some(vec![status]),
            },
            expect: Expect::Accepted,
        });
    }
    cases.push(Case {
        case: "an origin group failing over on every status it may name".to_string(),
        document: Document {
            origins: origins(),
            failover: Some(FAILOVER_STATUSES.to_vec()),
        },
        expect: Expect::Accepted,
    });
    // Statuses the set does not admit: a success, a redirect, a client error it leaves out and
    // a server error it leaves out — each alone, and each beside a status it does admit.
    for status in [200, 301, 414, 505] {
        cases.push(Case {
            case: format!("an origin group failing over on {status}"),
            document: Document {
                origins: origins(),
                failover: Some(vec![status]),
            },
            expect: status_refused(&[status]),
        });
        cases.push(Case {
            case: format!("an origin group failing over on 500 and {status}"),
            document: Document {
                origins: origins(),
                failover: Some(vec![500, status]),
            },
            expect: status_refused(&[status]),
        });
    }
    cases.push(Case {
        case: "an origin group failing over on two statuses outside the set".to_string(),
        document: Document {
            origins: origins(),
            failover: Some(vec![200, 301]),
        },
        expect: status_refused(&[200, 301]),
    });
    cases
}

/// RULE 3's rows.
fn custom_header_cases() -> Vec<Case> {
    let not_allowed = |name: &str| Expect::Refused {
        code: "InvalidArgument",
        message: format!("The parameter HeaderName : {name} is not allowed."),
    };
    let duplicate = |name: &str| Expect::Refused {
        code: "InvalidArgument",
        message: format!("The parameter HeaderName : {name} is invalid as it is a duplicate."),
    };
    let mut cases = vec![
        Case {
            case: "two headers CloudFront may add to one origin's requests".to_string(),
            document: Document {
                origins: vec![Origin::naming(
                    "primary",
                    &[("X-Probe-A", "a"), ("X-Probe-B", "b")],
                )],
                ..Document::default()
            },
            expect: Expect::Accepted,
        },
        Case {
            case: "one header named on each of two origins".to_string(),
            document: Document {
                origins: vec![
                    Origin::naming("primary", &[("X-Probe-A", "a")]),
                    Origin::naming("secondary", &[("X-Probe-A", "b")]),
                ],
                ..Document::default()
            },
            expect: Expect::Accepted,
        },
        Case {
            case: "a header named twice on one origin".to_string(),
            document: Document {
                origins: vec![Origin::naming(
                    "primary",
                    &[("X-Probe-A", "a"), ("X-Probe-A", "b")],
                )],
                ..Document::default()
            },
            expect: duplicate("X-Probe-A"),
        },
        Case {
            // A field name is case-insensitive, so the two spellings are one header.
            case: "a header named twice on one origin, in two spellings".to_string(),
            document: Document {
                origins: vec![Origin::naming(
                    "primary",
                    &[("X-Probe-A", "a"), ("x-probe-a", "b")],
                )],
                ..Document::default()
            },
            expect: duplicate("x-probe-a"),
        },
    ];
    // The namespace the service keeps for the headers it sends itself, and two entries of the
    // published catalogue the report that filed this rule did not cite — each in the case AWS
    // writes it and in another case, beside a header the origin may name.
    for reserved in ["X-Amz-Probe", "X-Amz-Cf-Id", "Max-Forwards", "Pragma"] {
        for written in [reserved.to_string(), reserved.to_uppercase()] {
            cases.push(Case {
                case: format!("an origin custom header the service keeps: {written:?}"),
                document: Document {
                    origins: vec![Origin::naming(
                        "primary",
                        &[("X-Probe-A", "a"), (written.as_str(), "overridden")],
                    )],
                    ..Document::default()
                },
                expect: not_allowed(&written),
            });
        }
    }
    cases
}

/// Every row of the three rules.
fn all_cases() -> Vec<Case> {
    let mut cases = timeout_cases();
    cases.extend(failover_status_cases());
    cases.extend(custom_header_cases());
    cases
}

/// How many distributions the account holds, which is what says a refused call stored nothing.
async fn stored_count(router: &MultiServiceRouter) -> usize {
    list_distributions(router, "")
        .await
        .root()
        .find_text("Quantity")
        .unwrap_or_default()
        .parse()
        .unwrap_or_default()
}

/// Hold `answer` to what `expect` says, and a refusal to having announced no resource.
fn assert_answer(case: &str, answer: &Answer, expect: &Expect, context: &str, success: u16) {
    match expect {
        Expect::Accepted => assert_eq!(
            answer.status, success,
            "case {case:?} ({context}): expected the configuration to be stored, got {} with {}",
            answer.status, answer.raw
        ),
        Expect::Refused { code, message } => {
            assert_eq!(
                answer.status, 400,
                "case {case:?} ({context}): expected HTTP 400, got {} with {}",
                answer.status, answer.raw
            );
            assert_eq!(
                answer.error_code(),
                *code,
                "case {case:?} ({context}): expected the error code {code:?}, got {:?} in {}",
                answer.error_code(),
                answer.raw
            );
            let answered = answer.root().find_text("Message").unwrap_or_default();
            assert_eq!(
                answered, message,
                "case {case:?} ({context}): expected {message:?}, got {answered:?}"
            );
            assert_eq!(
                answer.header("location"),
                "",
                "case {case:?} ({context}): a refused call creates nothing, so it announces no \
                 location, got {:?}",
                answer.header("location")
            );
        }
    }
}

/// Every row, on `CreateDistribution`: the configuration is stored or refused as the row says,
/// and a refused create leaves the account holding exactly the distributions it held.
#[tokio::test]
async fn an_origin_configuration_is_admitted_by_its_own_members_on_the_create() {
    let router = emulator();
    let mut stored = 0;

    for (index, case) in all_cases().into_iter().enumerate() {
        let reference = format!("origin-admission-{index}");
        let answer = create_distribution(&router, &case.document.xml(&reference)).await;
        assert_answer(&case.case, &answer, &case.expect, "CreateDistribution", 201);
        if matches!(case.expect, Expect::Accepted) {
            stored += 1;
            // What was stored reads back through the distribution's own read.
            let id = answer.root().text_at("Id").unwrap_or_default().to_string();
            let read = get_distribution(&router, &id).await;
            assert_eq!(
                read.status, 200,
                "case {:?}: expected the stored distribution to read back, got {} with {}",
                case.case, read.status, read.raw
            );
        }
        let count = stored_count(&router).await;
        assert_eq!(
            count, stored,
            "case {:?}: expected the account to hold {stored} distributions, got {count}",
            case.case
        );
    }
}

/// Every REFUSED row, on `UpdateDistribution`: the same configuration is refused the same way
/// against a stored distribution, which keeps the version it stood at.
#[tokio::test]
async fn an_origin_configuration_is_admitted_by_its_own_members_on_the_update() {
    let router = emulator();
    let created =
        create_distribution(&router, &Document::default().xml("origin-admission-update")).await;
    assert_eq!(
        created.status, 201,
        "the subject distribution must be created, got {} with {}",
        created.status, created.raw
    );
    let id = created.root().text_at("Id").unwrap_or_default().to_string();
    let etag = created.header("etag").to_string();

    for case in all_cases() {
        if matches!(case.expect, Expect::Accepted) {
            continue;
        }
        let body = case.document.xml("origin-admission-update");
        let answer = update_distribution(&router, &id, &body, Some(&etag)).await;
        assert_answer(&case.case, &answer, &case.expect, "UpdateDistribution", 200);
        let read = get_distribution(&router, &id).await;
        assert_eq!(
            read.header("etag"),
            etag,
            "case {:?}: expected the refused update to leave the version at {etag:?}, got {}",
            case.case,
            read.raw
        );
    }
}
