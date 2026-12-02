// SPDX-License-Identifier: CC0-1.0

//! How many TENANT PARAMETERS one templated member of a multi-tenant distribution's
//! configuration may reference, and what a templated member means for the origin access
//! control attached beside it — end to end over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing, restXml
//! (de)serialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! RULES:
//!
//! * a multi-tenant distribution's configuration is a TEMPLATE whose origin-addressing members
//!   (`Origin$DomainName`, `Origin$OriginPath`) may reference the parameters its
//!   `TenantConfig$ParameterDefinitions` declares
//!   (`smithy_query(query="shape",shape="TenantConfig,ParameterDefinition,Origin")`), and ONE
//!   such member may reference at most [`MAX_PARAMETERS_PER_FIELD`] of them. A member
//!   referencing more is refused `InvalidArgument` (HTTP 400) with the fixed sentence the
//!   service states for that condition — nothing of the request interpolated into it — and
//!   nothing is created or changed. The ceiling is PER FIELD, so two members each at the
//!   ceiling are admitted together;
//! * a templated member is no resolved ADDRESS: the value a fetch of that origin is addressed
//!   to is whatever each tenant's parameters substitute into it, so nothing about the service
//!   answering there can be read off the template. The origin access control attached to such
//!   an origin is therefore judged by the one half of its kind the configuration does state —
//!   the member the origin is SPECIFIED with — so an `s3` control on an origin specified as an
//!   Amazon S3 bucket is admitted however its domain name is templated, while a control on an
//!   origin specifying itself as another kind is still refused
//!   `IllegalOriginAccessConfiguration` (HTTP 400).
//!
//! The rows differ along what the rules generalise over: which templated member carries the
//! references (the domain name, the origin path, both), how many it carries (none, one, the
//! ceiling, one past it, two past it), and the call that submits the configuration
//! (`CreateDistribution`, `UpdateDistribution`). Every accepted row is read back, and every
//! refusal is asserted to have left the store as it was.
//!
//! The expected sentences are LITERALS here rather than the crate's own constants, so a
//! constant edited to some other wording fails this suite. The harness (the router and the
//! request helpers) is the distribution and origin access control suites', reused rather than
//! copied.

use smithy_server_runtime::MultiServiceRouter;

use crate::connection_mode_immutable::get_distribution_config;
use crate::distribution_lifecycle::{
    create_distribution, emulator, list_distributions, update_distribution, Answer, API_VERSION,
};
use crate::origin_access_control_lifecycle::create_control;

/// The AWS-managed cache policy `Managed-CachingOptimized`, which every default cache behaviour
/// below names.
const CACHING_OPTIMIZED: &str = "658327ea-f89d-4fab-a63d-7e88639e58f6";

/// The most tenant parameters ONE templated member may reference, spelled out here rather than
/// taken from the crate so a changed ceiling fails this suite.
const MAX_PARAMETERS_PER_FIELD: usize = 2;

/// The sentence a configuration whose member references more parameters than the ceiling is
/// refused with: fixed text in full, naming neither the member, the parameters nor the ceiling.
const TOO_MANY_PARAMETERS: &str =
    "Your request exceeds the maximum number of parameters per field. Specify fewer parameters \
     and try again.";

/// The sentence `IllegalOriginAccessConfiguration` carries for a control attached to an origin
/// of another kind.
const ILLEGAL_PAIRING: &str = "Illegal configuration: The origin type and OAC origin type differ";

/// The parameter names every configuration below declares, in the order it declares them —
/// enough of them that a member can reference two past the ceiling.
///
/// `ParameterName`'s pattern is `^[a-zA-Z0-9-_]+$`
/// (`smithy_query(query="shape",shape="ParameterDefinition")`), which every name here is inside.
const PARAMETERS: [&str; 4] = ["tenantName", "stage", "region-label", "bucketLabel"];

/// The member an origin is SPECIFIED with, which is the half of its kind a templated
/// configuration still states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Specified {
    /// `S3OriginConfig`, with the empty `OriginAccessIdentity` the model documents for a bucket
    /// reached through an origin access control.
    S3Bucket,
    /// `CustomOriginConfig`, which is "an origin that is not an Amazon S3 bucket".
    CustomOrigin,
}

impl Specified {
    fn xml(self) -> &'static str {
        match self {
            Specified::S3Bucket => {
                "<S3OriginConfig><OriginAccessIdentity></OriginAccessIdentity></S3OriginConfig>"
            }
            Specified::CustomOrigin => {
                "<CustomOriginConfig><HTTPPort>80</HTTPPort><HTTPSPort>443</HTTPSPort>\
                 <OriginProtocolPolicy>https-only</OriginProtocolPolicy></CustomOriginConfig>"
            }
        }
    }
}

/// One multi-tenant configuration a client submits: how its two templated members are written,
/// what the origin is specified as, and which control it names.
#[derive(Debug, Clone)]
struct Config {
    reference: String,
    comment: String,
    /// `Origin$DomainName`.
    domain_name: String,
    /// `Origin$OriginPath`, or `None` to leave the member out entirely.
    origin_path: Option<String>,
    specified: Specified,
    /// The `OriginAccessControlId` the origin names, or `None` for an origin fronted by
    /// nothing.
    control: Option<String>,
}

impl Config {
    /// The `DistributionConfig` document, with its members in the order the model declares
    /// them (`smithy_query(query="shape",shape="DistributionConfig")`).
    ///
    /// Every row is a TENANT-ONLY configuration declaring [`PARAMETERS`], so a member may
    /// reference any of those names and the only thing a row varies is how many it references.
    /// `PriceClass` is left out: the member "only supports standard distributions".
    fn xml(&self) -> String {
        let mut out = format!(
            "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
             <CallerReference>{}</CallerReference>\
             <Origins><Quantity>1</Quantity><Items><Origin>\
             <Id>S3Origin</Id><DomainName>{}</DomainName>",
            self.reference, self.domain_name
        );
        if let Some(origin_path) = &self.origin_path {
            out.push_str(&format!("<OriginPath>{origin_path}</OriginPath>"));
        }
        out.push_str(self.specified.xml());
        if let Some(control) = &self.control {
            out.push_str(&format!(
                "<OriginAccessControlId>{control}</OriginAccessControlId>"
            ));
        }
        out.push_str(&format!(
            "</Origin></Items></Origins>\
             <DefaultCacheBehavior><TargetOriginId>S3Origin</TargetOriginId>\
             <ViewerProtocolPolicy>https-only</ViewerProtocolPolicy>\
             <CachePolicyId>{CACHING_OPTIMIZED}</CachePolicyId></DefaultCacheBehavior>\
             <Comment>{}</Comment><Enabled>false</Enabled>",
            self.comment
        ));
        // `ParameterDefinitions` is a list whose member carries no `xmlName`
        // (`smithy_query(query="shape",shape="ParameterDefinitions")`), so each entry travels
        // in the restXml default `<member>` element. A required schema states no default
        // value: the tenant supplies it.
        out.push_str("<TenantConfig><ParameterDefinitions>");
        for name in PARAMETERS {
            out.push_str(&format!(
                "<member><Name>{name}</Name><Definition><StringSchema>\
                 <Required>true</Required></StringSchema></Definition></member>"
            ));
        }
        out.push_str("</ParameterDefinitions></TenantConfig>");
        out.push_str("<ConnectionMode>tenant-only</ConnectionMode></DistributionConfig>");
        out
    }
}

/// A domain name interpolating `references` of the declared parameters into the resource label
/// of a bucket's own endpoint host, so the host is a template of an Amazon S3 address.
fn templated_domain_name(references: usize) -> String {
    let mut label = String::new();
    for name in PARAMETERS.iter().take(references) {
        label.push_str(&format!("{{{{{name}}}}}-"));
    }
    format!("{label}assets.s3.us-east-1.amazonaws.com")
}

/// An origin path interpolating `references` of the declared parameters, one per path segment.
fn templated_origin_path(references: usize) -> String {
    let mut path = String::new();
    for name in PARAMETERS.iter().take(references) {
        path.push_str(&format!("/{{{{{name}}}}}"));
    }
    format!("{path}/assets")
}

/// One origin access control of `origin_type`, created through the API; answers its `Id`.
async fn control(router: &MultiServiceRouter, case: &str, name: &str, origin_type: &str) -> String {
    let body = format!(
        "<OriginAccessControlConfig \
         xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <Name>{name}</Name><Description>the tenant parameter limit suite</Description>\
         <SigningProtocol>sigv4</SigningProtocol><SigningBehavior>always</SigningBehavior>\
         <OriginAccessControlOriginType>{origin_type}</OriginAccessControlOriginType>\
         </OriginAccessControlConfig>"
    );
    let created = create_control(router, &body).await;
    assert_eq!(
        created.status, 201,
        "case {case}: expected HTTP 201 from CreateOriginAccessControl, got {} with {}",
        created.status, created.raw
    );
    created
        .root()
        .find_text("Id")
        .unwrap_or_else(|| panic!("case {case}: the created control reports no Id"))
        .to_string()
}

/// One row of the per-field table: how many parameters each templated member references.
struct Row {
    case: &'static str,
    /// References in `DomainName`.
    in_domain_name: usize,
    /// References in `OriginPath`, or `None` to leave the member out entirely.
    in_origin_path: Option<usize>,
}

impl Row {
    /// Whether the ceiling admits this row: every member it states is at or under it.
    fn admitted(&self) -> bool {
        self.in_domain_name <= MAX_PARAMETERS_PER_FIELD
            && self
                .in_origin_path
                .is_none_or(|count| count <= MAX_PARAMETERS_PER_FIELD)
    }

    /// This row's configuration, naming `control` on an origin specified as a bucket.
    fn config(&self, control: &str) -> Config {
        Config {
            reference: format!("tenant-field-{}", self.case.replace(' ', "-")),
            comment: format!("the configuration of {}", self.case),
            domain_name: templated_domain_name(self.in_domain_name),
            origin_path: self.in_origin_path.map(templated_origin_path),
            specified: Specified::S3Bucket,
            control: Some(control.to_string()),
        }
    }
}

/// The table: the ceiling read from both sides, in each templated member and in both at once.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "no reference in either member",
            in_domain_name: 0,
            in_origin_path: Some(0),
        },
        Row {
            case: "one reference in the domain name",
            in_domain_name: 1,
            in_origin_path: None,
        },
        Row {
            case: "the ceiling of references in the domain name",
            in_domain_name: MAX_PARAMETERS_PER_FIELD,
            in_origin_path: None,
        },
        Row {
            case: "the ceiling of references in the origin path",
            in_domain_name: 0,
            in_origin_path: Some(MAX_PARAMETERS_PER_FIELD),
        },
        Row {
            case: "the ceiling of references in each member at once",
            in_domain_name: MAX_PARAMETERS_PER_FIELD,
            in_origin_path: Some(MAX_PARAMETERS_PER_FIELD),
        },
        Row {
            case: "one reference past the ceiling in the domain name",
            in_domain_name: MAX_PARAMETERS_PER_FIELD + 1,
            in_origin_path: None,
        },
        Row {
            case: "two references past the ceiling in the domain name",
            in_domain_name: MAX_PARAMETERS_PER_FIELD + 2,
            in_origin_path: None,
        },
        Row {
            case: "one reference past the ceiling in the origin path",
            in_domain_name: 0,
            in_origin_path: Some(MAX_PARAMETERS_PER_FIELD + 1),
        },
        Row {
            case: "the ceiling in the domain name and one past it in the origin path",
            in_domain_name: MAX_PARAMETERS_PER_FIELD,
            in_origin_path: Some(MAX_PARAMETERS_PER_FIELD + 1),
        },
    ]
}

/// Assert `answer` is the per-field refusal: HTTP 400, `InvalidArgument` and the fixed sentence,
/// with nothing of the request in it.
fn assert_too_many_parameters(answer: &Answer, case: &str, operation: &str, named: &[&str]) {
    assert_eq!(
        answer.status, 400,
        "case {case:?} ({operation}): expected HTTP 400, got {} with {}",
        answer.status, answer.raw
    );
    assert_eq!(
        answer.error_code(),
        "InvalidArgument",
        "case {case:?} ({operation}): expected InvalidArgument, got {:?} in {}",
        answer.error_code(),
        answer.raw
    );
    let stated = answer.root().find_text("Message").unwrap_or_default();
    assert_eq!(
        stated, TOO_MANY_PARAMETERS,
        "case {case:?} ({operation}): expected {TOO_MANY_PARAMETERS:?}, got {stated:?}"
    );
    for value in named {
        assert!(
            !stated.contains(value),
            "case {case:?} ({operation}): expected nothing of the request in the sentence, got \
             {stated:?}"
        );
    }
}

/// The templated members the configuration `id` is stored with.
async fn stored_members(
    router: &MultiServiceRouter,
    id: &str,
    case: &str,
) -> (String, String) {
    let read = get_distribution_config(router, id).await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: expected HTTP 200 reading the configuration back, got {} with {}",
        read.status, read.raw
    );
    let origin = read
        .root()
        .at("Origins/Items/Origin")
        .unwrap_or_else(|| panic!("case {case:?}: the configuration carries no origin: {}", read.raw));
    (
        origin.text_at("DomainName").unwrap_or_default().to_string(),
        origin.text_at("OriginPath").unwrap_or_default().to_string(),
    )
}

/// RULE: a create admits a templated member referencing at most the ceiling, refuses one past
/// it with the fixed sentence, and stores nothing for a refusal — while the `s3` control on the
/// templated bucket origin is admitted throughout, since a template states no address to judge.
#[tokio::test]
async fn a_create_admits_at_most_the_per_field_parameter_ceiling() {
    let router = emulator();
    let control_id = control(&router, "the per-field table", "tenant-field-control", "s3").await;
    let mut accepted = 0usize;

    for row in rows() {
        let case = row.case;
        let config = row.config(&control_id);
        let answer = create_distribution(&router, &config.xml()).await;

        if row.admitted() {
            assert_eq!(
                answer.status, 201,
                "case {case:?}: expected HTTP 201, got {} with {}",
                answer.status, answer.raw
            );
            accepted += 1;
            // The templated members ROUND TRIP: a read answers the template the create stored,
            // with nothing substituted into it.
            let id = answer.root().text_at("Id").unwrap_or_default().to_string();
            let (domain_name, origin_path) = stored_members(&router, &id, case).await;
            assert_eq!(
                domain_name, config.domain_name,
                "case {case:?}: expected the submitted domain name, got {domain_name:?}"
            );
            assert_eq!(
                origin_path,
                config.origin_path.clone().unwrap_or_default(),
                "case {case:?}: expected the submitted origin path, got {origin_path:?}"
            );
            continue;
        }

        assert_too_many_parameters(
            &answer,
            case,
            "CreateDistribution",
            &[PARAMETERS[0], &control_id, &config.domain_name],
        );
    }

    // Every refusal created nothing: the store holds exactly the admitted rows.
    let page = list_distributions(&router, "").await;
    assert_eq!(
        page.root().text_at("Quantity"),
        Some(accepted.to_string().as_str()),
        "expected the store to hold only the {accepted} admitted configurations, got {}",
        page.raw
    );
}

/// RULE: an update is held to the same ceiling — widening an admitted member past it is refused
/// with the same sentence and leaves the stored configuration exactly as it was.
#[tokio::test]
async fn an_update_cannot_widen_a_member_past_the_per_field_ceiling() {
    let router = emulator();
    let case = "an update widening the origin path";
    let control_id = control(&router, case, "tenant-field-update-control", "s3").await;

    let stored = Config {
        reference: "tenant-field-update".to_string(),
        comment: "the configuration an update widens".to_string(),
        domain_name: templated_domain_name(1),
        origin_path: Some(templated_origin_path(MAX_PARAMETERS_PER_FIELD)),
        specified: Specified::S3Bucket,
        control: Some(control_id.clone()),
    };
    let created = create_distribution(&router, &stored.xml()).await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: expected HTTP 201 from the create, got {} with {}",
        created.status, created.raw
    );
    let id = created.root().text_at("Id").unwrap_or_default().to_string();
    let etag = created.header("etag").to_string();

    // One past the ceiling in each member in turn, from the configuration that is stored.
    let widened = [
        (
            "the origin path widened past the ceiling",
            Config {
                origin_path: Some(templated_origin_path(MAX_PARAMETERS_PER_FIELD + 1)),
                ..stored.clone()
            },
        ),
        (
            "the domain name widened past the ceiling",
            Config {
                domain_name: templated_domain_name(MAX_PARAMETERS_PER_FIELD + 1),
                ..stored.clone()
            },
        ),
    ];
    for (widened_case, config) in widened {
        let answer = update_distribution(&router, &id, &config.xml(), Some(&etag)).await;
        assert_too_many_parameters(
            &answer,
            widened_case,
            "UpdateDistribution",
            &[PARAMETERS[0], &control_id, &config.domain_name],
        );

        // Nothing was written: the stored members and the version token both stand, so the next
        // row submits under the same precondition.
        let (domain_name, origin_path) = stored_members(&router, &id, widened_case).await;
        assert_eq!(
            (domain_name.as_str(), origin_path.as_str()),
            (
                stored.domain_name.as_str(),
                stored.origin_path.as_deref().unwrap_or_default()
            ),
            "case {widened_case:?}: expected the stored members to be untouched, got \
             ({domain_name:?}, {origin_path:?})"
        );
        let read = get_distribution_config(&router, &id).await;
        assert_eq!(
            read.header("etag"),
            etag,
            "case {widened_case:?}: expected the version token to be untouched, got {:?}",
            read.header("etag")
        );
    }

    // The control: an update that keeps every member at or under the ceiling lands, so the
    // refusals above are about the count and nothing else.
    let narrowed = Config {
        comment: "the configuration after an admitted update".to_string(),
        origin_path: Some(templated_origin_path(1)),
        ..stored.clone()
    };
    let accepted = update_distribution(&router, &id, &narrowed.xml(), Some(&etag)).await;
    assert_eq!(
        accepted.status, 200,
        "case {case:?}: expected HTTP 200 from an admitted update, got {} with {}",
        accepted.status, accepted.raw
    );
    let (_domain_name, origin_path) = stored_members(&router, &id, case).await;
    assert_eq!(
        origin_path,
        narrowed.origin_path.clone().unwrap_or_default(),
        "case {case:?}: expected the admitted update to store its origin path, got {origin_path:?}"
    );
}

/// RULE: a TEMPLATED address is no address, so the control attached to such an origin is judged
/// by the member the origin is specified with: an `s3` control on a bucket origin is admitted
/// however its domain name is templated, and one on an origin specifying itself as another kind
/// is still refused.
#[tokio::test]
async fn a_templated_address_is_judged_by_the_kind_the_origin_specifies() {
    let router = emulator();
    let case = "a templated origin fronted by an s3 control";
    let control_id = control(&router, case, "tenant-field-kind-control", "s3").await;

    // Every form a templated domain name takes here: the whole leftmost label, part of it, and
    // a template whose references sit in a path instead.
    let templated: [(&str, String, Option<String>); 3] = [
        (
            "a domain name whose resource label is a parameter",
            format!("{{{{{}}}}}.s3.us-east-1.amazonaws.com", PARAMETERS[0]),
            None,
        ),
        (
            "a domain name interpolating the ceiling of parameters",
            templated_domain_name(MAX_PARAMETERS_PER_FIELD),
            None,
        ),
        (
            "a templated origin path under a plain bucket host",
            "assets.s3.us-east-1.amazonaws.com".to_string(),
            Some(templated_origin_path(MAX_PARAMETERS_PER_FIELD)),
        ),
    ];

    for (index, (templated_case, domain_name, origin_path)) in templated.into_iter().enumerate() {
        let bucket = Config {
            reference: format!("tenant-field-kind-{index}"),
            comment: format!("the configuration of {templated_case}"),
            domain_name: domain_name.clone(),
            origin_path: origin_path.clone(),
            specified: Specified::S3Bucket,
            control: Some(control_id.clone()),
        };
        let answer = create_distribution(&router, &bucket.xml()).await;
        assert_eq!(
            answer.status, 201,
            "case {templated_case:?}: expected HTTP 201 for an s3 control on a bucket origin, \
             got {} with {}",
            answer.status, answer.raw
        );
        let id = answer.root().text_at("Id").unwrap_or_default().to_string();
        let (stored_domain, _path) = stored_members(&router, &id, templated_case).await;
        assert_eq!(
            stored_domain, domain_name,
            "case {templated_case:?}: expected the template to be stored as submitted, got \
             {stored_domain:?}"
        );

        // The same templated address, with the origin specifying itself as a kind the control is
        // not for: the half of the kind the configuration DOES state still refuses it.
        let custom = Config {
            reference: format!("tenant-field-kind-custom-{index}"),
            specified: Specified::CustomOrigin,
            ..bucket.clone()
        };
        let refused = create_distribution(&router, &custom.xml()).await;
        assert_eq!(
            refused.status, 400,
            "case {templated_case:?}: expected HTTP 400 for an s3 control on a custom origin, \
             got {} with {}",
            refused.status, refused.raw
        );
        assert_eq!(
            refused.error_code(),
            "IllegalOriginAccessConfiguration",
            "case {templated_case:?}: expected IllegalOriginAccessConfiguration, got {:?} in {}",
            refused.error_code(),
            refused.raw
        );
        let stated = refused.root().find_text("Message").unwrap_or_default();
        assert_eq!(
            stated, ILLEGAL_PAIRING,
            "case {templated_case:?}: expected {ILLEGAL_PAIRING:?}, got {stated:?}"
        );
    }
}
