// SPDX-License-Identifier: CC0-1.0

//! The mutual-TLS TRUST-STORE plane of a CloudFormation-deployed estate, driven afterwards
//! through the API of the service that owns it — the flow a client uses to stand up mTLS in one
//! template and then ask Elastic Load Balancing what the trust store it deployed protects, what
//! policy is on it, and whether it can be taken away again.
//!
//! Four services have to agree for that to hold, which is why this suite lives here:
//! CloudFormation deploys the stack and publishes an identity for each resource, Amazon EC2 owns
//! the network the load balancer is placed in, Amazon S3 holds the CA certificate bundle the
//! trust store is built from, Certificate Manager owns the certificates the HTTPS listener
//! presents, and Elastic Load Balancing owns the load balancer, the listener and the trust
//! store. Everything runs over ONE engine, assembled exactly as the binary assembles it, so what
//! is asserted is what each service persisted.
//!
//! RULE, in four parts, each about where a VALUE comes from rather than about one deployment:
//!
//! 1. The identity a stack publishes for a resource of another service (its `Ref`, and so its
//!    outputs) is the identifier that service RESOLVES — for a trust store the ARN its create
//!    answered, never the name the declaration carried, which that service's reads refuse.
//! 2. A trust store's associations are the resources whose traffic it authenticates, and the
//!    resource that terminates the connection is the LOAD BALANCER — so
//!    `DescribeTrustStoreAssociations` reports the ARN of the load balancer that owns the
//!    mutual-TLS listener, once per load balancer however many of its listeners authenticate
//!    against the store, and never a listener's own ARN.
//! 3. A resource-policy read resolves whatever ARN names a stored resource of that kind: a trust
//!    store that carries no policy is a 200 whose body states the empty policy document, and the
//!    one modelled refusal is reserved for an ARN that names nothing.
//! 4. A refusal states the rule the caller broke in the service's own words: a delete of a trust
//!    store something is still associated with is `TrustStoreInUse` with the sentence AWS words
//!    that class in, carrying the request's own `TrustStoreArn` as its only variable part.
//!
//! The rows differ along what the rule generalises over: whether the template NAMES the trust
//! store or leaves the name to CloudFormation, how many CA certificates the bundle it is built
//! from holds, and how many mutual-TLS listeners of ONE load balancer authenticate against it
//! (one, and two — still one association).
//!
//! No expected value is a literal of a recording: every identifier is read back out of the
//! service that minted it — Certificate Manager for the certificates, CloudFormation for what
//! the stack published, Elastic Load Balancing for what it holds — and each bundle is built from
//! certificate material Certificate Manager really issued, so the certificate count asserted
//! below is the number of certificates a parser accepted.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

// The ONE writer of Elastic Load Balancing's awsQuery wire and of the certificate that reaches
// `ISSUED` this test crate keeps (`all/elbv2_certificate_in_use_by_acm.rs`), and the ONE assembly
// of the whole emulator beside CloudFormation's own wire
// (`all/elbv2_stack_enabled_access_logs_verify_their_destination.rs`): nothing here spells either
// again.
use crate::elbv2_certificate_in_use_by_acm::{elbv2, elbv2_ok, issued_certificate};
use crate::elbv2_stack_enabled_access_logs_verify_their_destination::{
    authorization, build_router, cloudformation, reported_failures,
};
// The ONE element readers this test crate keeps for awsQuery suites (`all/query_wire.rs`:
// "Nothing new should write another one — call this module").
use crate::query_wire::{elements, opt_element, outputs_of};

/// The Region every request below is addressed to and signed for, which is the Region the shared
/// wire helpers sign for as well.
const REGION: &str = "us-west-2";

/// The `StackStatus` a deployment of this estate must reach.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The `TrustStoreStatus` Elastic Load Balancing reports a trust store it has finished building
/// in, which is what the stack's resource waited for.
const TRUST_STORE_ACTIVE: &str = "ACTIVE";

/// The `awsQueryError` codes Elastic Load Balancing refuses a trust-store call with
/// (`smithy_query(query="operation",operation="DeleteTrustStore,DescribeTrustStoreAssociations,\
/// GetResourcePolicy")`: each modelled error's own `awsQueryError` code).
const TRUST_STORE_NOT_FOUND: &str = "TrustStoreNotFound";
const TRUST_STORE_IN_USE: &str = "TrustStoreInUse";
const RESOURCE_NOT_FOUND: &str = "ResourceNotFound";

/// What a policy read reports for a trust store nothing attached a policy to: the empty JSON
/// document, which also satisfies `GetResourcePolicyOutput$Policy`'s `@length` minimum of 1.
const EMPTY_POLICY: &str = "{}";

/// The resource-type segment a trust store's ARN and a load balancer's ARN carry, which is the
/// part of the value this suite is about: the association names a load balancer, and the
/// published identity names a trust store.
const TRUST_STORE_SEGMENT: &str = "truststore/";
const LOAD_BALANCER_SEGMENT: &str = "loadbalancer/";

/// How many characters the identifier Elastic Load Balancing assigns inside a trust store's ARN
/// carries: 16 lowercase hexadecimal, the form that service's own minting produces.
const ASSIGNED_ID_HEX_DIGITS: usize = 16;

/// The `TrustStoreName` bound a name CloudFormation generates is held to (`@length(max: 32)`,
/// pattern `^([a-zA-Z0-9]+-)*[a-zA-Z0-9]+$`).
const TRUST_STORE_NAME_MAX: usize = 32;

/// The template AWS Private CA issues a root authority its OWN certificate under, and the key
/// and signing algorithms the bundle's authorities are minted with — an elliptic-curve pair, so
/// nothing here waits on a search for RSA primes.
const ROOT_CA_TEMPLATE: &str = "arn:aws:acm-pca:::template/RootCACertificate/V1";
const CA_KEY_ALGORITHM: &str = "EC_prime256v1";
const CA_SIGNING_ALGORITHM: &str = "SHA256WITHECDSA";

/// The status AWS Private CA reports an authority that exists and holds no certificate yet in.
const PENDING_CERTIFICATE: &str = "PENDING_CERTIFICATE";

/// The logical id of each resource the template declares that an assertion below names.
const STORE: &str = "Store";
const ALB: &str = "Alb";

/// The output keys the stack publishes the identities under.
const STORE_REF: &str = "StoreRef";
const STORE_ARN_ATTRIBUTE: &str = "StoreArnAttribute";
const ALB_REF: &str = "AlbRef";

/// The security policy the HTTPS listeners declare, one Elastic Load Balancing publishes.
const SSL_POLICY: &str = "ELBSecurityPolicy-2016-08";

/// The key the CA certificate bundle of a row is staged under in its own bucket.
const BUNDLE_KEY: &str = "mtls/ca-bundle.pem";

/// How long a wait below gives the condition it polls for, and how often it looks again.
///
/// Every wait is for the CONDITION — a stack status that is no longer in progress, a trust store
/// Elastic Load Balancing reports ready — so the deadline is only the backstop that turns
/// something nothing will ever satisfy into a readable failure instead of a hang, and it is
/// generous.
const DEADLINE: Duration = Duration::from_secs(120);
const LOOK: Duration = Duration::from_millis(50);

/// One row: the stack it deploys, where its bundle is staged, the network it is placed in,
/// whether its template names the trust store, how many CA certificates the staged bundle holds,
/// and the ports of the mutual-TLS listeners that authenticate against it.
struct Row {
    case: &'static str,
    stack: &'static str,
    bucket: &'static str,
    /// The first two octets of the row's own VPC, so one row's network is never another's.
    prefix: &'static str,
    /// The `Name` the template states, or `None` for a row that leaves it to CloudFormation.
    declared_name: Option<&'static str>,
    certificates: usize,
    listener_ports: &'static [i32],
}

/// One request against Amazon S3's REST surface, path-style — the addressing a client staging a
/// bundle uses and the emulated service routes on.
async fn s3(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Vec<u8>,
) -> (u16, String) {
    let host = format!("s3.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("authorization", authorization("s3"))
        .header("content-type", "application/octet-stream")
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = Box::pin(router.dispatch(request)).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).into_owned(),
    )
}

/// One AWS Private CA call over its `awsJson1_1` wire, answered with its status and parsed body.
async fn acm_pca(
    router: &MultiServiceRouter,
    operation: &str,
    body: &serde_json::Value,
) -> (u16, serde_json::Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("acm-pca.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("ACMPrivateCA.{operation}"))
        .header("authorization", authorization("acm-pca"))
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = Box::pin(router.dispatch(request)).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(serde_json::Value::Null);
    (status, parsed)
}

/// One AWS Private CA call that must succeed.
async fn acm_pca_ok(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &serde_json::Value,
) -> serde_json::Value {
    let (status, answered) = acm_pca(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must answer 200, got {status} {answered}"
    );
    answered
}

/// The PEM certificate of ONE root certificate authority AWS Private CA really minted — the
/// material a CA certificates bundle is made of.
///
/// Driven through that service's own documented procedure for a root authority: the authority is
/// created, its certification request is signed by itself under the root template, and the
/// certificate it issued is read back. Every step that service owes on its own clock is POLLED
/// for, never waited out: a created authority publishes its request, and an issuance has its
/// certificate, when that service says so.
async fn root_ca_certificate(
    router: &MultiServiceRouter,
    case: &str,
    common_name: &str,
) -> String {
    let created = acm_pca_ok(
        router,
        case,
        "CreateCertificateAuthority",
        &json!({
            "CertificateAuthorityConfiguration": {
                "KeyAlgorithm": CA_KEY_ALGORITHM,
                "SigningAlgorithm": CA_SIGNING_ALGORITHM,
                "Subject": {"CommonName": common_name}
            },
            "CertificateAuthorityType": "ROOT"
        }),
    )
    .await;
    let authority = created["CertificateAuthorityArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no CertificateAuthorityArn in {created}"))
        .to_string();

    // The authority holds no certificate until it has published the request that asks for one.
    let deadline = Instant::now() + DEADLINE;
    let csr = loop {
        let (status, answered) = acm_pca(
            router,
            "GetCertificateAuthorityCsr",
            &json!({"CertificateAuthorityArn": authority}),
        )
        .await;
        if status == 200 {
            break answered["Csr"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no Csr in {answered}"))
                .to_string();
        }
        let reported = acm_pca_ok(
            router,
            case,
            "DescribeCertificateAuthority",
            &json!({"CertificateAuthorityArn": authority}),
        )
        .await;
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected a certification request for {authority}, last reported \
             {:?} ({PENDING_CERTIFICATE} is the status that publishes one)",
            reported["CertificateAuthority"]["Status"]
        );
        tokio::time::sleep(LOOK).await;
    };

    let issued = acm_pca_ok(
        router,
        case,
        "IssueCertificate",
        &json!({
            "CertificateAuthorityArn": authority,
            "Csr": ::aws_smithy_types::base64::encode(csr.as_bytes()),
            "SigningAlgorithm": CA_SIGNING_ALGORITHM,
            "TemplateArn": ROOT_CA_TEMPLATE,
            "Validity": {"Type": "YEARS", "Value": 10},
        }),
    )
    .await;
    let certificate_arn = issued["CertificateArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no CertificateArn in {issued}"))
        .to_string();

    let deadline = Instant::now() + DEADLINE;
    loop {
        let (status, answered) = acm_pca(
            router,
            "GetCertificate",
            &json!({
                "CertificateAuthorityArn": authority,
                "CertificateArn": certificate_arn,
            }),
        )
        .await;
        if status == 200 {
            return answered["Certificate"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no Certificate in {answered}"))
                .to_string();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected AWS Private CA to hold the certificate it issued \
             ({certificate_arn}), got {status} {answered}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// The everything-after-the-sixth-field part of an ARN: its resource segment, which is what says
/// WHICH KIND of resource the value names.
fn resource_segment(arn: &str) -> String {
    arn.splitn(6, ':').nth(5).unwrap_or_default().to_string()
}

/// The `(name, assigned id)` a trust store ARN carries, held to the form Elastic Load Balancing
/// mints (`arn:aws:elasticloadbalancing:<region>:<account>:truststore/<name>/<16 hex>`).
fn trust_store_parts(case: &str, arn: &str) -> (String, String) {
    assert!(
        arn.starts_with(&format!("arn:aws:elasticloadbalancing:{REGION}:")),
        "case {case:?}: expected an Elastic Load Balancing ARN in {REGION}, got {arn:?}"
    );
    let segment = resource_segment(arn);
    let rest = segment.strip_prefix(TRUST_STORE_SEGMENT).unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected a {TRUST_STORE_SEGMENT}<name>/<id> resource segment, got \
             {segment:?} in {arn:?}"
        )
    });
    let (name, assigned) = rest.split_once('/').unwrap_or_else(|| {
        panic!("case {case:?}: expected <name>/<assigned id> after the ARN's type, got {arn:?}")
    });
    assert!(
        assigned.len() == ASSIGNED_ID_HEX_DIGITS
            && assigned
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        "case {case:?}: expected the {ASSIGNED_ID_HEX_DIGITS}-hexadecimal identifier Elastic Load \
         Balancing assigns, got {assigned:?} in {arn:?}"
    );
    (name.to_string(), assigned.to_string())
}

/// The whole template of one row: the network, an internal Application Load Balancer, the trust
/// store built from the staged bundle, one HTTPS listener per declared port whose mutual
/// authentication verifies client certificates against that trust store, and the `Ref` outputs the
/// rule is read through.
fn template(row: &Row) -> String {
    let Row {
        bucket,
        prefix,
        declared_name,
        listener_ports,
        ..
    } = row;
    let mut body = String::from("Parameters:\n  ListenerCertificateArn:\n    Type: String\n");
    body.push_str("Resources:\n");
    body.push_str(&format!(
        "  Vpc:\n    Type: AWS::EC2::VPC\n    Properties:\n      CidrBlock: {prefix}.0.0/16\n"
    ));
    for (ordinal, zone) in ["a", "b"].into_iter().enumerate() {
        body.push_str(&format!(
            "  Subnet{upper}:\n    Type: AWS::EC2::Subnet\n    Properties:\n      \
             VpcId: !Ref Vpc\n      CidrBlock: {prefix}.{octet}.0/24\n      \
             AvailabilityZone: {REGION}{zone}\n",
            upper = zone.to_uppercase(),
            octet = ordinal + 1,
        ));
    }
    body.push_str(
        "  Sg:\n    Type: AWS::EC2::SecurityGroup\n    Properties:\n      \
         GroupDescription: the group the declared load balancer is placed in\n      \
         VpcId: !Ref Vpc\n",
    );
    body.push_str(&format!(
        "  {ALB}:\n    Type: AWS::ElasticLoadBalancingV2::LoadBalancer\n    Properties:\n      \
         Type: application\n      Scheme: internal\n      Subnets:\n        \
         - !Ref SubnetA\n        - !Ref SubnetB\n      SecurityGroups:\n        - !Ref Sg\n"
    ));
    body.push_str(&format!(
        "  {STORE}:\n    Type: AWS::ElasticLoadBalancingV2::TrustStore\n    Properties:\n"
    ));
    if let Some(name) = declared_name {
        body.push_str(&format!("      Name: {name}\n"));
    }
    body.push_str(&format!(
        "      CaCertificatesBundleS3Bucket: {bucket}\n      \
         CaCertificatesBundleS3Key: {BUNDLE_KEY}\n"
    ));
    for (index, port) in listener_ports.iter().enumerate() {
        body.push_str(&format!(
            "  {id}:\n    Type: AWS::ElasticLoadBalancingV2::Listener\n    Properties:\n      \
             LoadBalancerArn: !Ref {ALB}\n      Port: {port}\n      Protocol: HTTPS\n      \
             SslPolicy: {SSL_POLICY}\n      Certificates:\n        \
             - CertificateArn: !Ref ListenerCertificateArn\n      MutualAuthentication:\n        \
             Mode: verify\n        TrustStoreArn: !Ref {STORE}\n      DefaultActions:\n        \
             - Type: fixed-response\n          FixedResponseConfig:\n            \
             StatusCode: \"404\"\n            ContentType: text/plain\n            \
             MessageBody: no rule matched\n",
            id = listener_id(index),
        ));
    }
    body.push_str(&format!(
        "Outputs:\n  {STORE_REF}:\n    Value: !Ref {STORE}\n  {STORE_ARN_ATTRIBUTE}:\n    \
         Value: !GetAtt {STORE}.TrustStoreArn\n  {ALB_REF}:\n    Value: !Ref {ALB}\n"
    ));
    for index in 0..listener_ports.len() {
        let id = listener_id(index);
        body.push_str(&format!("  {id}Ref:\n    Value: !Ref {id}\n"));
    }
    body
}

/// The logical id of the row's `index`-th mutual-TLS listener.
fn listener_id(index: usize) -> String {
    format!("Listener{}", ["A", "B", "C"][index])
}

/// Wait until the stack's operation has settled, and answer the `DescribeStacks` body that saw
/// it.
async fn settled_stack(router: &MultiServiceRouter, case: &str, stack: &str) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (status, described) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeStacks must answer 200, got {status} with {described}"
        );
        let reported = opt_element(&described, "StackStatus").unwrap_or_default();
        if !reported.ends_with("_IN_PROGRESS") {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the stack's operation to settle, last reported \
             {reported:?}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// What `DescribeTrustStores` reports for one ARN: its name, status and certificate count, or the
/// status and refusal code the read earned.
async fn described_trust_store(
    router: &MultiServiceRouter,
    arn: &str,
) -> Result<(String, String, String), (u16, String)> {
    let (status, body) = elbv2(
        router,
        "DescribeTrustStores",
        &[("TrustStoreArns.member.1", arn)],
    )
    .await;
    if status != 200 {
        return Err((status, opt_element(&body, "Code").unwrap_or_default()));
    }
    Ok((
        opt_element(&body, "Name").unwrap_or_default(),
        opt_element(&body, "Status").unwrap_or_default(),
        opt_element(&body, "NumberOfCaCertificates").unwrap_or_default(),
    ))
}

/// The resources `DescribeTrustStoreAssociations` reports the trust store `arn` names as
/// associated with, as the set a client joining them back to its infrastructure reads.
async fn associations_of(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
) -> BTreeSet<String> {
    let body = elbv2_ok(
        router,
        case,
        "DescribeTrustStoreAssociations",
        &[("TrustStoreArn", arn)],
    )
    .await;
    elements(&body, "ResourceArn").into_iter().collect()
}

/// The policy read of one ARN: the status, the refusal code where it was refused, and the policy
/// document where it was served.
async fn read_policy(
    router: &MultiServiceRouter,
    arn: &str,
) -> (u16, Option<String>, Option<String>) {
    let (status, body) = elbv2(router, "GetResourcePolicy", &[("ResourceArn", arn)]).await;
    (
        status,
        opt_element(&body, "Code"),
        elements(&body, "Policy").into_iter().next(),
    )
}

/// The sentence Elastic Load Balancing refuses a `DeleteTrustStore` of a trust store some
/// resource is still associated with, as AWS words that class: fixed text with the request's own
/// `TrustStoreArn` quoted into it as the only variable part.
///
/// Written out here, beside the assertion, so this suite pins the wording independently of the
/// handler that produces it.
fn in_use_message(trust_store_arn: &str) -> String {
    format!("Trust store with ARN '{trust_store_arn}' is currently associated")
}

/// The sentence that service refuses a call addressing a trust store by an ARN it holds none
/// under with, worded about the ARN the request carried.
fn arn_not_found_message(arn: &str) -> String {
    format!("Trust store ARN '{arn}' not found")
}

/// Deploy one row and hold the four services to the rule.
async fn deploy_and_drive_the_trust_store_plane(row: &Row) {
    let case = row.case;
    let router = build_router();

    // The certificates the estate uses, each minted by the service that owns it: the listeners'
    // shared default certificate from Certificate Manager, carried to `ISSUED` because that is
    // the only status a listener presents one in, and the CA certificates the staged bundle holds
    // from AWS Private CA, which is where a CA certificate comes from.
    let listener_certificate =
        issued_certificate(&router, case, "mtls-listener.example.com").await;
    let mut bundle = String::new();
    for ordinal in 0..row.certificates {
        let common_name = format!("ca{ordinal}.example.com");
        bundle.push_str(&root_ca_certificate(&router, case, &common_name).await);
    }

    // The bundle is an object a client really wrote, through Amazon S3's own wire. A create
    // addressed to a Region other than the one a bucket is placed in by default states where it
    // goes (`CreateBucketConfiguration$LocationConstraint`).
    let (status, body) = s3(
        &router,
        "PUT",
        &format!("/{}", row.bucket),
        format!(
            "<CreateBucketConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
             <LocationConstraint>{REGION}</LocationConstraint></CreateBucketConfiguration>"
        )
        .into_bytes(),
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "case {case:?}: the bundle bucket must be created first, got {status} with {body}"
    );
    let (status, body) = s3(
        &router,
        "PUT",
        &format!("/{}/{BUNDLE_KEY}", row.bucket),
        bundle.clone().into_bytes(),
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "case {case:?}: the CA bundle must be staged first, got {status} with {body}"
    );

    let (status, body) = cloudformation(
        &router,
        "CreateStack",
        &[
            ("StackName", row.stack),
            ("TemplateBody", &template(row)),
            ("Parameters.member.1.ParameterKey", "ListenerCertificateArn"),
            ("Parameters.member.1.ParameterValue", &listener_certificate),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateStack must be accepted, got {status} with {body}"
    );
    let described = settled_stack(&router, case, row.stack).await;
    let reported = opt_element(&described, "StackStatus").unwrap_or_default();
    assert_eq!(
        reported, CREATE_COMPLETE,
        "case {case:?}: the deployment must complete, got {reported:?}; the failures it reported: \
         {:?}",
        reported_failures(&router, row.stack).await
    );

    let outputs = outputs_of(&described);
    let published = outputs
        .get(STORE_REF)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: no {STORE_REF} output in {described}"));
    let load_balancer = outputs
        .get(ALB_REF)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: no {ALB_REF} output in {described}"));
    let listeners: Vec<String> = (0..row.listener_ports.len())
        .map(|index| {
            let key = format!("{}Ref", listener_id(index));
            outputs
                .get(&key)
                .cloned()
                .unwrap_or_else(|| panic!("case {case:?}: no {key} output in {described}"))
        })
        .collect();

    // 1. The identity the stack published is the ARN Elastic Load Balancing minted, and the
    //    attribute that carries the same ARN agrees with it.
    let (name, _) = trust_store_parts(case, &published);
    assert_eq!(
        outputs.get(STORE_ARN_ATTRIBUTE).map(String::as_str),
        Some(published.as_str()),
        "case {case:?}: expected the TrustStoreArn attribute to be the ARN the Ref resolves to, \
         got {outputs:?}"
    );
    match row.declared_name {
        // The name the template stated is a SEGMENT of the published ARN (which
        // `trust_store_parts` above has already held to the minted form), not the published
        // value itself.
        Some(declared) => assert_eq!(
            name, declared,
            "case {case:?}: expected the trust store the template named, got {published:?}"
        ),
        None => assert!(
            !name.is_empty()
                && name.len() <= TRUST_STORE_NAME_MAX
                && !name.starts_with('-')
                && !name.ends_with('-')
                && !name.contains("--")
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'),
            "case {case:?}: expected a generated name TrustStoreName admits, got {name:?}"
        ),
    }
    // That ARN resolves in the service that owns the trust store, which reports it ready and
    // carrying the certificates it counted in the staged bundle.
    let deadline = Instant::now() + DEADLINE;
    let reported = loop {
        let reported = described_trust_store(&router, &published).await;
        let settled = matches!(&reported, Ok((_, status, _)) if status == TRUST_STORE_ACTIVE);
        if settled || Instant::now() >= deadline {
            break reported;
        }
        tokio::time::sleep(LOOK).await;
    };
    assert_eq!(
        reported,
        Ok((
            name.clone(),
            TRUST_STORE_ACTIVE.to_string(),
            row.certificates.to_string()
        )),
        "case {case:?}: expected Elastic Load Balancing to hold {published:?} as \
         {name:?}/{TRUST_STORE_ACTIVE} with {} certificates",
        row.certificates
    );
    // And the NAME is not an identity that service resolves, which is why the published one has
    // to be the ARN: the same read addressed by the name is refused for the value it carried.
    let (status, refused) = elbv2(
        &router,
        "DescribeTrustStoreAssociations",
        &[("TrustStoreArn", &name)],
    )
    .await;
    assert_eq!(
        (
            status,
            opt_element(&refused, "Code").unwrap_or_default(),
            elements(&refused, "Message").into_iter().next()
        ),
        (
            400,
            TRUST_STORE_NOT_FOUND.to_string(),
            Some(arn_not_found_message(&name))
        ),
        "case {case:?}: expected the bare name to resolve nothing, got {status} with {refused}"
    );

    // 2. The trust store is associated with the LOAD BALANCER whose listeners authenticate client
    //    certificates against it — once, however many of its listeners do.
    let associated = associations_of(&router, case, &published).await;
    assert_eq!(
        associated,
        BTreeSet::from([load_balancer.clone()]),
        "case {case:?}: expected the association to be with the load balancer the stack \
         published ({load_balancer}), got {associated:?}"
    );
    for resource in &associated {
        let segment = resource_segment(resource);
        assert!(
            segment.starts_with(LOAD_BALANCER_SEGMENT),
            "case {case:?}: expected a {LOAD_BALANCER_SEGMENT}... resource segment, got \
             {segment:?}"
        );
        assert!(
            !listeners.contains(resource),
            "case {case:?}: expected no listener ARN among the associations, got {resource:?}"
        );
        // …and it is an ARN a read of the load balancer itself resolves.
        elbv2_ok(
            &router,
            case,
            "DescribeLoadBalancers",
            &[("LoadBalancerArns.member.1", resource)],
        )
        .await;
    }

    // 3. The policy read of that trust store is served, carrying the empty policy document
    //    because nothing attached a policy to it — and it reports, so the read after it answers
    //    the same.
    for read in ["the first read", "the read after it"] {
        let answered = read_policy(&router, &published).await;
        assert_eq!(
            answered,
            (200, None, Some(EMPTY_POLICY.to_string())),
            "case {case:?} on {read}: expected 200 and {EMPTY_POLICY:?} for a trust store no \
             policy is attached to"
        );
    }

    // 4. The delete of a trust store that association stands on is refused in that service's own
    //    words, which is what makes the association real rather than reported.
    let (status, refused) = elbv2(
        &router,
        "DeleteTrustStore",
        &[("TrustStoreArn", &published)],
    )
    .await;
    assert_eq!(
        (
            status,
            opt_element(&refused, "Code").unwrap_or_default(),
            elements(&refused, "Message").into_iter().next()
        ),
        (
            400,
            TRUST_STORE_IN_USE.to_string(),
            Some(in_use_message(&published))
        ),
        "case {case:?}: expected the in-use refusal AWS words this class in, got {status} with \
         {refused}"
    );

    // The association is given up when the listeners stop authenticating against the store, and
    // the same delete is then served — so the refusal above was about the association and not
    // about the trust store.
    for listener in &listeners {
        elbv2_ok(
            &router,
            case,
            "ModifyListener",
            &[
                ("ListenerArn", listener),
                ("MutualAuthentication.Mode", "off"),
            ],
        )
        .await;
    }
    let associated = associations_of(&router, case, &published).await;
    assert!(
        associated.is_empty(),
        "case {case:?}: expected no association once no listener authenticates against the \
         store, got {associated:?}"
    );
    elbv2_ok(
        &router,
        case,
        "DeleteTrustStore",
        &[("TrustStoreArn", &published)],
    )
    .await;

    // …and once nothing is held under that ARN, each read refuses it with its OWN modelled
    // refusal: the policy read's `ResourceNotFound`, the association read's `TrustStoreNotFound`.
    let answered = read_policy(&router, &published).await;
    assert_eq!(
        answered,
        (400, Some(RESOURCE_NOT_FOUND.to_string()), None),
        "case {case:?}: expected the policy read of a deleted trust store to be refused \
         {RESOURCE_NOT_FOUND}"
    );
    let (status, refused) = elbv2(
        &router,
        "DescribeTrustStoreAssociations",
        &[("TrustStoreArn", &published)],
    )
    .await;
    assert_eq!(
        (
            status,
            opt_element(&refused, "Code").unwrap_or_default(),
            elements(&refused, "Message").into_iter().next()
        ),
        (
            400,
            TRUST_STORE_NOT_FOUND.to_string(),
            Some(arn_not_found_message(&published))
        ),
        "case {case:?}: expected the association read of a deleted trust store to be refused \
         {TRUST_STORE_NOT_FOUND}, got {status} with {refused}"
    );
}

/// RULE: the trust store a stack declares is published as the ARN Elastic Load Balancing minted,
/// is associated with the load balancer whose mutual-TLS listener authenticates against it,
/// answers a policy read with the empty document, and refuses its delete while that association
/// stands.
#[tokio::test]
async fn a_named_stack_trust_store_drives_the_mutual_tls_plane() {
    deploy_and_drive_the_trust_store_plane(&Row {
        case: "a trust store the template names, of one CA certificate, with one mTLS listener",
        stack: "elbv2-ts-plane-named",
        bucket: "elbv2-ts-plane-named",
        prefix: "10.41",
        declared_name: Some("cfn-ts-plane-named"),
        certificates: 1,
        listener_ports: &[443],
    })
    .await;
}

/// The same rule where CloudFormation names the trust store, the bundle holds more than one CA
/// certificate, and TWO listeners of the one load balancer authenticate against it — still one
/// association, with the load balancer.
#[tokio::test]
async fn a_generated_stack_trust_store_is_one_association_for_two_listeners() {
    deploy_and_drive_the_trust_store_plane(&Row {
        case: "a trust store CloudFormation names, of two CA certificates, with two mTLS \
               listeners",
        stack: "elbv2-ts-plane-generated",
        bucket: "elbv2-ts-plane-generated",
        prefix: "10.42",
        declared_name: None,
        certificates: 2,
        listener_ports: &[443, 8443],
    })
    .await;
}
