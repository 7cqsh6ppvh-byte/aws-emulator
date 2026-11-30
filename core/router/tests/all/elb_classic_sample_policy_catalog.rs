// SPDX-License-Identifier: CC0-1.0

//! The Classic Elastic Load Balancing SAMPLE-POLICY CATALOGUE, as the WHOLE router serves
//! it: `DescribeLoadBalancerPolicies` with no `LoadBalancerName`.
//!
//! The rule under test, which the operation's own documentation states
//! (`smithy_query(query="doc",shape="DescribeLoadBalancerPolicies")`: "If you don't specify
//! a load balancer name, the action returns descriptions of the specified sample policies,
//! or descriptions of all sample policies. The names of the sample policies have the
//! `ELBSample-` prefix."): a describe that names no load balancer answers from the set of
//! SSL negotiation configurations the service PREDEFINES — every one of them when the
//! request names no policy. Each description carries the policy's name, its policy type and
//! the WHOLE attribute set of that type, every attribute valued enabled or disabled
//! (`smithy_query(query="shape",shape="PolicyDescription")`: `PolicyName`,
//! `PolicyTypeName`, `PolicyAttributeDescriptions` of `{AttributeName, AttributeValue}`).
//!
//! This suite needs the WHOLE router rather than the service alone: the
//! `elasticloadbalancing` SigV4 name is shared by three emulated services (see
//! `elb_family_claim_table.rs`), so which of them answers an awsQuery `POST /` for this
//! action — and therefore whether a caller enumerating the catalogue is served at all — is
//! a property of the assembled router. The service crate's own `sample_policy_catalog.rs`
//! suite pins the catalogue's content against a router carrying that one service; this one
//! pins that the production front door serves the same answer.
//!
//! The harness here is also what the sibling suite
//! `elb_classic_sample_policy_catalog_on_the_router.rs` drives its selection table through,
//! so both read one answer the same way.
//!
//! Assembling the router costs stack (see `boot_serve.rs`), so it is built — and every
//! request driven — on an explicitly sized thread.

use std::collections::BTreeMap;
use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use smithy_server_runtime::MultiServiceRouter;
use tokio::runtime::Runtime;

use crate::query_wire::{block_of, elements, form_encode, nested_members_of};

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The API version the Classic model declares, as every awsQuery body of these suites names
/// it.
const CLASSIC_VERSION: &str = "2012-06-01";

/// The region every request is signed for. A sample policy belongs to no load balancer and
/// to no region, so the region only has to be one a request can be signed for.
const REGION: &str = "us-east-1";

/// The prefix the name of every sample policy carries, from the operation's own
/// documentation: "The names of the sample policies have the ELBSample- prefix."
const SAMPLE_PREFIX: &str = "ELBSample-";

/// The policy type a sample policy configures: an SSL negotiation configuration.
///
/// Source: the policy types the Classic Load Balancer documentation publishes for
/// `DescribeLoadBalancerPolicyTypes`.
const SSL_NEGOTIATION_POLICY_TYPE: &str = "SSLNegotiationPolicyType";

/// The two values an attribute of that policy type is reported with: a configuration either
/// enables the protocol or the cipher suite the attribute names, or it does not.
pub(crate) const ENABLED: &str = "true";
pub(crate) const DISABLED: &str = "false";

/// Rows of the SSL negotiation policy type a description must report, whatever the
/// configuration: one per SSL/TLS protocol version a configuration can turn on, and the row
/// that says the server's cipher order wins.
///
/// Source: the predefined-SSL-security-policy table of the Classic Load Balancer
/// documentation (its protocol rows and its server cipher-order row).
const PROTOCOL_ROWS: &[&str] = &[
    "Protocol-TLSv1",
    "Protocol-SSLv3",
    "Protocol-TLSv1.1",
    "Protocol-TLSv1.2",
];
const SERVER_CIPHER_ORDER_ROW: &str = "Server-Defined-Cipher-Order";

/// Cipher rows of that policy type the catalogue is asked about here — deliberately
/// including suites the issues filed about this operation did not cite (the ephemeral
/// Diffie-Hellman rows, Camellia, triple-DES, the RC4 rows), so a catalogue shortened to the
/// suites one recording quoted fails this suite.
///
/// Source: the cipher rows of the same published table.
const CIPHER_ROWS: &[&str] = &[
    "ECDHE-ECDSA-AES128-GCM-SHA256",
    "ECDHE-RSA-AES128-SHA",
    "DHE-RSA-AES128-SHA",
    "AES256-SHA",
    "DHE-DSS-AES128-SHA",
    "CAMELLIA128-SHA",
    "DES-CBC3-SHA",
    "RC4-MD5",
];

/// One description as the catalogue reported it: the policy's name and type, and its
/// attribute rows in the order the description carried them.
#[derive(Debug, Clone)]
pub(crate) struct Reported {
    pub(crate) policy_name: String,
    pub(crate) policy_type_name: String,
    /// The attribute names, in document order — `PolicyAttributeDescriptions` is a list, so
    /// the order is part of what a caller reads.
    pub(crate) attribute_names: Vec<String>,
    /// Each attribute's reported value, by name.
    pub(crate) values: BTreeMap<String, String>,
}

#[test]
fn the_shared_front_door_serves_the_whole_predefined_sample_policy_catalogue() {
    with_router(|router, runtime| {
        let (status, body) = runtime.block_on(describe(router, &[]));
        assert_eq!(
            status, 200,
            "a describe naming no load balancer must be served by the Classic model, got \
             {status} with {body}"
        );
        let catalogue = reported(&body);
        assert!(
            !catalogue.is_empty(),
            "the catalogue must describe at least one predefined sample policy, got {body}"
        );

        // Every description: the documented name prefix, the SSL negotiation policy type,
        // and the whole attribute set of that type with each row enabled or disabled.
        let roster = catalogue[0].attribute_names.clone();
        for policy in &catalogue {
            let case = policy.policy_name.as_str();
            assert!(
                case.starts_with(SAMPLE_PREFIX),
                "case {case:?}: a sample policy's name must carry the documented \
                 {SAMPLE_PREFIX:?} prefix"
            );
            assert_eq!(
                policy.policy_type_name, SSL_NEGOTIATION_POLICY_TYPE,
                "case {case:?}: a sample policy configures SSL negotiation, got {:?}",
                policy.policy_type_name
            );
            assert_eq!(
                policy.attribute_names, roster,
                "case {case:?}: every description reports the one attribute set of its \
                 policy type, in one order, got {:?}",
                policy.attribute_names
            );
            for row in PROTOCOL_ROWS
                .iter()
                .chain(std::iter::once(&SERVER_CIPHER_ORDER_ROW))
                .chain(CIPHER_ROWS.iter())
            {
                let value = policy.values.get(*row).map(String::as_str);
                assert!(
                    value == Some(ENABLED) || value == Some(DISABLED),
                    "case {case:?}: the policy type's {row:?} row must be reported enabled \
                     or disabled, got {value:?}"
                );
            }
            assert!(
                CIPHER_ROWS
                    .iter()
                    .any(|row| policy.values.get(*row).map(String::as_str) == Some(ENABLED)),
                "case {case:?}: a cipher configuration must enable at least one of the \
                 published cipher suites, got {:?}",
                policy.values
            );
        }

        // Each policy is catalogued ONCE: a caller reading the catalogue by name finds one
        // description per predefined configuration.
        let mut names: Vec<&str> = catalogue
            .iter()
            .map(|policy| policy.policy_name.as_str())
            .collect();
        let reported_count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(
            names.len(),
            reported_count,
            "the catalogue must describe each predefined policy once, got {names:?}"
        );
    });
}

/// Build the production router over one shared engine on an explicitly sized thread, and
/// drive `body` against it.
///
/// Here, once, because both suites of this catalogue need the whole router and a runtime
/// with the IO and TIME drivers a service's background work needs.
pub(crate) fn with_router(body: impl FnOnce(&MultiServiceRouter, &Runtime) + Send + 'static) {
    std::thread::Builder::new()
        .name("elb-sample-catalogue".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(move || {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a current-thread runtime");
            body(&router, &runtime);
        })
        .expect("spawn the catalogue thread")
        .join()
        .expect("the shared front door must serve the sample-policy catalogue");
}

/// POST one `DescribeLoadBalancerPolicies` naming `policy_names` and NO load balancer — the
/// sample-catalogue form of the call — and answer its status and body.
pub(crate) async fn describe(
    router: &MultiServiceRouter,
    policy_names: &[&str],
) -> (u16, String) {
    let mut body = format!("Action=DescribeLoadBalancerPolicies&Version={CLASSIC_VERSION}");
    for (at, policy_name) in policy_names.iter().enumerate() {
        body.push_str(&format!(
            "&PolicyNames.member.{}={}",
            at + 1,
            form_encode(policy_name)
        ));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("http://localhost/")
        .header("content-type", "application/x-www-form-urlencoded")
        .header("host", "elasticloadbalancing.us-east-1.amazonaws.com")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/\
                 elasticloadbalancing/aws4_request, SignedHeaders=host, \
                 Signature=not-verified"
            ),
        )
        .body(bytes::Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// The `PolicyDescriptions` of a success envelope, in the order it reported them.
pub(crate) fn reported(body: &str) -> Vec<Reported> {
    let Some(descriptions) = block_of(body, "PolicyDescriptions") else {
        return Vec::new();
    };
    // The members carry a list of their own, so the descriptions are split at their
    // MATCHING closing tags rather than at the first one — see `nested_members_of`.
    nested_members_of(descriptions)
        .into_iter()
        .map(|description| {
            let attributes = block_of(description, "PolicyAttributeDescriptions").unwrap_or("");
            let rows: Vec<(String, String)> = nested_members_of(attributes)
                .into_iter()
                .map(|attribute| {
                    (
                        first(attribute, "AttributeName"),
                        first(attribute, "AttributeValue"),
                    )
                })
                .collect();
            Reported {
                policy_name: first(description, "PolicyName"),
                policy_type_name: first(description, "PolicyTypeName"),
                attribute_names: rows.iter().map(|(name, _)| name.clone()).collect(),
                values: rows.into_iter().collect(),
            }
        })
        .collect()
}

/// The text of the first `<name>` element of `xml`, or the empty string when it carries
/// none — which reads as "not reported" in both suites.
pub(crate) fn first(xml: &str, name: &str) -> String {
    elements(xml, name).into_iter().next().unwrap_or_default()
}
