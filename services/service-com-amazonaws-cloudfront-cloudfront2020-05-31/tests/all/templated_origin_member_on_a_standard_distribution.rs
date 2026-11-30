// SPDX-License-Identifier: CC0-1.0

//! A TEMPLATED origin member on a configuration that is not a multi-tenant distribution's,
//! end to end over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing, restXml
//! (de)serialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! The rule under test: the members of a distribution configuration that address the origin
//! (`Origin$DomainName`, `Origin$OriginPath`) are a TEMPLATE only for a multi-tenant
//! distribution, whose tenants supply the values CloudFront substitutes into them
//! (`smithy_query(query="shape",shape="TenantConfig,ParameterDefinition,Origin")`). A
//! configuration that does not declare the tenant-only connection mode describes a standard
//! distribution, which serves its own traffic and has nothing substituted into it — so a
//! tenant-parameter reference in one of its templated members names a value that cannot
//! exist and the configuration is refused `InvalidArgument` (HTTP 400) naming that member,
//! on every path that stores a configuration, storing nothing.
//!
//! That refusal takes PRECEDENCE over the rule about the `TenantConfig` member itself, which
//! "only supports multi-tenant distributions. You can't specify this field for standard
//! distributions": of a standard configuration that both carries the member AND references a
//! parameter in a templated member, the reference is what the service answers — a client
//! that discriminates `InvalidArgument` by its text (the shape carries nothing else:
//! `smithy_query(query="shape",shape="InvalidArgument")`) is pointed at the member it has to
//! change. With no reference in any templated member, the same configuration is refused for
//! the member it may not carry, which is what makes the first answer a precedence and not a
//! coincidence.
//!
//! The rows below span what the rule generalises over: which templated member carries the
//! reference (and, with one in each, which of them the refusal names), how many references
//! one member carries, whether the reference is the whole member or embedded in a longer
//! value, and which parameter names the configuration declares. Each row is submitted on
//! every create path — `CreateDistribution` and `CreateDistributionWithTags`, which store
//! the one configuration — in each of the three ways a document says it is NOT a
//! multi-tenant distribution's, and every refusal is asserted to have left nothing behind:
//! the store is empty under BOTH connection modes afterwards, and the caller reference the
//! refused creates were sent under is still free, which the row's control then uses. The
//! control is the same configuration declaring `tenant-only`: it is accepted, stores both
//! templated members verbatim, and is listed under that mode — so the connection mode is the
//! only difference between the refused document and the accepted one.
//!
//! The wire harness is the lifecycle suite's, the configuration builder the connection-mode
//! suite's, the second create path the Lambda@Edge suite's and the connection-mode listings
//! the partition suite's, each reused rather than copied.

use service_com_amazonaws_cloudfront_cloudfront2020_05_31::state::{
    unresolvable_parameter_member_message, TENANT_CONFIG_ON_DIRECT_DISTRIBUTION_MESSAGE,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::connection_mode_immutable::{
    get_distribution_config, TenancyConfig, DIRECT, TENANT_ONLY,
};
use crate::distribution_lifecycle::{
    create_distribution, emulator, get_distribution, list_distributions, Answer,
};
use crate::distributions_by_connection_mode::{list_by_mode, listed_ids, CONNECTION_MODES};
use crate::lambda_edge_association::create_distribution_with_tags;

/// The two paths that CREATE a distribution from a submitted configuration. Both store the
/// one configuration under the one set of rules, so every row is asserted on each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CreatePath {
    /// `POST /2020-05-31/distribution`.
    Plain,
    /// `POST /2020-05-31/distribution?WithTags`.
    WithTags,
}

/// Every create path, named as the operation a client calls.
const CREATE_PATHS: [(&str, CreatePath); 2] = [
    ("CreateDistribution", CreatePath::Plain),
    ("CreateDistributionWithTags", CreatePath::WithTags),
];

impl CreatePath {
    /// Submit `config` — a `DistributionConfig` document — on this path.
    async fn submit(self, router: &MultiServiceRouter, config: &str) -> Answer {
        match self {
            CreatePath::Plain => create_distribution(router, config).await,
            CreatePath::WithTags => create_distribution_with_tags(router, config).await,
        }
    }
}

/// How a document says it is NOT a multi-tenant distribution's configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standard {
    /// `ConnectionMode` states `direct` and the document carries the `TenantConfig` whose
    /// definitions declare every name it references: wrong in both ways at once, which is
    /// what fixes the precedence between the two rules.
    DirectCarryingDefinitions,
    /// `ConnectionMode` states `direct` and the document carries no `TenantConfig`.
    DirectWithoutDefinitions,
    /// The document states no tenancy member at all, which is the standard distribution
    /// `ConnectionMode`'s own default describes.
    NoTenancyMember,
}

/// Every way of declaring a standard distribution, each named for the case report.
const STANDARD_DECLARATIONS: [(&str, Standard); 3] = [
    (
        "stating direct and carrying its definitions",
        Standard::DirectCarryingDefinitions,
    ),
    (
        "stating direct with no definitions",
        Standard::DirectWithoutDefinitions,
    ),
    ("stating no tenancy member", Standard::NoTenancyMember),
];

/// One configuration under test: the parameters it declares and the templated members that
/// reference them.
#[derive(Debug, Clone)]
struct Row {
    case: &'static str,
    /// The names `TenantConfig$ParameterDefinitions` declares — every name the members below
    /// reference, so the document is one a multi-tenant distribution could be created from.
    parameters: Vec<&'static str>,
    /// `Origin$DomainName` of the single origin.
    domain_name: &'static str,
    /// `Origin$OriginPath`, or `None` to leave the member out entirely.
    origin_path: Option<&'static str>,
    /// The member the refusal names, in the form the service states it: the model's member
    /// name with its first letter in lower case. With a reference in each templated member it
    /// is the one the configuration states first.
    member: &'static str,
}

impl Row {
    /// This row's document declaring `tenant-only`, which is the one a multi-tenant
    /// distribution is created from: the control every refusal is measured against.
    fn multi_tenant(&self) -> TenancyConfig {
        TenancyConfig {
            domain_name: self.domain_name.to_string(),
            origin_path: self.origin_path.map(str::to_string),
            parameters: Some(self.parameters.clone()),
            connection_mode: Some(TENANT_ONLY),
            ..TenancyConfig::new(&self.reference())
        }
    }

    /// The same document said to be a STANDARD distribution's in one of the three ways.
    fn standard(&self, declaration: Standard) -> TenancyConfig {
        TenancyConfig {
            parameters: match declaration {
                Standard::DirectCarryingDefinitions => Some(self.parameters.clone()),
                Standard::DirectWithoutDefinitions | Standard::NoTenancyMember => None,
            },
            connection_mode: match declaration {
                Standard::DirectCarryingDefinitions | Standard::DirectWithoutDefinitions => {
                    Some(DIRECT)
                }
                Standard::NoTenancyMember => None,
            },
            ..self.multi_tenant()
        }
    }

    /// The same standard document with NO reference in either templated member: the other
    /// side of the precedence, which is refused for the member it may not carry.
    fn standard_without_references(&self) -> TenancyConfig {
        TenancyConfig {
            domain_name: "origin.example.com".to_string(),
            origin_path: Some("/static".to_string()),
            ..self.standard(Standard::DirectCarryingDefinitions)
        }
    }

    /// A caller reference of this row's own, so the rows never collide — and ONE per row, so
    /// the control proves the refused creates spent it on nothing.
    fn reference(&self) -> String {
        format!("ref-{}", self.case.replace(' ', "-"))
    }
}

/// The table every assertion below runs over.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the whole origin path is a reference",
            parameters: vec!["TenantPath"],
            domain_name: "origin.example.com",
            origin_path: Some("/{{TenantPath}}"),
            member: "originPath",
        },
        Row {
            case: "a reference inside a longer origin path",
            parameters: vec!["tenantName"],
            domain_name: "origin.example.com",
            origin_path: Some("/assets/{{tenantName}}/v1"),
            member: "originPath",
        },
        Row {
            case: "two references in the origin path",
            parameters: vec!["tenantName", "stage"],
            domain_name: "origin.example.com",
            origin_path: Some("/{{tenantName}}/{{stage}}"),
            member: "originPath",
        },
        Row {
            case: "a reference in the origin domain name",
            parameters: vec!["tenantName"],
            domain_name: "{{tenantName}}.example.com",
            origin_path: None,
            member: "domainName",
        },
        Row {
            // Both templated members carry one: the refusal names the member the
            // configuration states first, which is the domain name.
            case: "a reference in each templated member",
            parameters: vec!["tenantName", "stage"],
            domain_name: "{{tenantName}}.example.com",
            origin_path: Some("/{{stage}}"),
            member: "domainName",
        },
    ]
}

/// Assert `answer` is the `InvalidArgument` refusal stating `sentence`, and that it created
/// nothing a client could be handed.
fn assert_refusal(answer: &Answer, case: &str, sentence: &str) {
    assert_eq!(
        answer.status, 400,
        "case {case}: expected HTTP 400, got {} with {}",
        answer.status, answer.raw
    );
    assert_eq!(
        answer.error_code(),
        "InvalidArgument",
        "case {case}: expected InvalidArgument, got {:?} in {}",
        answer.error_code(),
        answer.raw
    );
    let message = answer.root().find_text("Message").unwrap_or_default();
    assert_eq!(
        message, sentence,
        "case {case}: expected {sentence:?}, got {message:?}"
    );
    assert_eq!(
        answer.header("location"),
        "",
        "case {case}: expected no Location on a refusal, got {:?}",
        answer.header("location")
    );
}

/// Assert the store holds no distribution at all: neither connection-mode listing reports
/// one, and neither does the unfiltered listing.
async fn assert_nothing_stored(router: &MultiServiceRouter, case: &str) {
    for mode in CONNECTION_MODES {
        let answer = list_by_mode(router, mode, "").await;
        assert_eq!(
            answer.status, 200,
            "case {case}: expected HTTP 200 listing {mode}, got {} with {}",
            answer.status, answer.raw
        );
        let ids = listed_ids(answer.root());
        assert!(
            ids.is_empty(),
            "case {case}: expected no distribution under {mode}, got {ids:?}"
        );
    }
    let page = list_distributions(router, "").await;
    assert_eq!(
        page.root().text_at("Quantity"),
        Some("0"),
        "case {case}: expected an empty store, got {}",
        page.raw
    );
}

/// Assert the distribution `id` reports `submitted`'s templated members verbatim, through
/// both readers of a stored configuration.
async fn assert_stored_verbatim(
    router: &MultiServiceRouter,
    id: &str,
    case: &str,
    submitted: &TenancyConfig,
) {
    let read = get_distribution(router, id).await;
    assert_eq!(
        read.status, 200,
        "case {case}: expected HTTP 200 from GetDistribution, got {} with {}",
        read.status, read.raw
    );
    let config = get_distribution_config(router, id).await;
    assert_eq!(
        config.status, 200,
        "case {case}: expected HTTP 200 from GetDistributionConfig, got {} with {}",
        config.status, config.raw
    );
    let origins = [
        (
            "GetDistribution",
            read.root().at("DistributionConfig/Origins/Items/Origin"),
            &read,
        ),
        (
            "GetDistributionConfig",
            config.root().at("Origins/Items/Origin"),
            &config,
        ),
    ];
    for (reader, origin, answer) in origins {
        let origin = origin.unwrap_or_else(|| {
            panic!("case {case} ({reader}): the answer carries no origin: {}", answer.raw)
        });
        assert_eq!(
            origin.text_at("DomainName"),
            Some(submitted.domain_name.as_str()),
            "case {case} ({reader}): expected the submitted domain name {:?}, got {:?}",
            submitted.domain_name,
            origin.text_at("DomainName")
        );
        assert_eq!(
            origin.text_at("OriginPath"),
            // A configuration that states no origin path runs with the empty one, which the
            // service resolves into the stored record — so that is what a read answers with.
            Some(submitted.origin_path.as_deref().unwrap_or_default()),
            "case {case} ({reader}): expected the submitted origin path {:?}, got {:?}",
            submitted.origin_path,
            origin.text_at("OriginPath")
        );
    }
}

/// A reference in a templated member of a configuration that is not a multi-tenant
/// distribution's is refused naming that member, on every create path and however the
/// document says it is a standard distribution's — and the same document declaring
/// `tenant-only` is accepted and stores the member verbatim.
#[tokio::test]
async fn a_standard_configuration_may_reference_no_tenant_parameter() {
    for row in rows() {
        let router = emulator();
        let sentence = unresolvable_parameter_member_message(row.member);

        for (path_name, path) in CREATE_PATHS {
            for (declaration_name, declaration) in STANDARD_DECLARATIONS {
                let case = format!("{} on {path_name} {declaration_name}", row.case);
                let answer = path
                    .submit(&router, &row.standard(declaration).xml())
                    .await;
                assert_refusal(&answer, &case, &sentence);
                // A refused create claims nothing: no distribution under either connection
                // mode, so the refusal is not a distribution stored under some other
                // tenancy.
                assert_nothing_stored(&router, &case).await;
            }
        }

        // The control, under the caller reference every refusal above was sent with — so it
        // also proves the refused creates spent no reference: the identical document
        // declaring `tenant-only` is accepted, because nothing but the connection mode
        // differs.
        let case = format!("{} declaring tenant-only", row.case);
        let submitted = row.multi_tenant();
        let created = create_distribution(&router, &submitted.xml()).await;
        assert_eq!(
            created.status, 201,
            "case {case}: expected HTTP 201, got {} with {}",
            created.status, created.raw
        );
        let id = created
            .root()
            .text_at("Id")
            .unwrap_or_default()
            .to_string();
        assert_stored_verbatim(&router, &id, &case, &submitted).await;

        // And it is the multi-tenant distribution it declared itself: listed under that
        // mode, and under no other.
        for mode in CONNECTION_MODES {
            let answer = list_by_mode(&router, mode, "").await;
            let ids = listed_ids(answer.root());
            let expected: Vec<String> = if mode == TENANT_ONLY {
                vec![id.clone()]
            } else {
                Vec::new()
            };
            assert_eq!(
                ids, expected,
                "case {case}: expected {expected:?} under {mode}, got {ids:?}"
            );
        }
    }
}

/// The other side of the precedence: the SAME standard configuration with no reference in
/// any templated member is refused for the `TenantConfig` member it may not carry — so the
/// refusal above is decided by the reference, not by the member.
#[tokio::test]
async fn a_standard_configuration_carrying_no_reference_is_refused_for_the_member() {
    for row in rows() {
        let router = emulator();

        for (path_name, path) in CREATE_PATHS {
            let case = format!("{} with its references removed on {path_name}", row.case);
            let answer = path
                .submit(&router, &row.standard_without_references().xml())
                .await;
            assert_refusal(&answer, &case, TENANT_CONFIG_ON_DIRECT_DISTRIBUTION_MESSAGE);
            assert_nothing_stored(&router, &case).await;
        }
    }
}
