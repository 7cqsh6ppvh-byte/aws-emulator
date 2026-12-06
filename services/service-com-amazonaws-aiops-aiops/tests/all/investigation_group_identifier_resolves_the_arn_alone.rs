// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for WHAT addresses an investigation group.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`,
//! restJson1 serialization, the modelled-constraint walk and the handlers — so what is
//! asserted is what a signed AWS SDK request observes.
//!
//! The rule under test: an investigation group is addressed by its own ARN and by
//! nothing else, so an `{identifier}` that is not a stored group's exact ARN resolves no
//! group and the operation answers the modelled `ResourceNotFoundException` — HTTP 404,
//! error code `ResourceNotFoundException`, message "InvestigationGroup does not exist."
//! — even when the identifier is exactly the name of a group the Region holds. The
//! modelled `InvestigationGroupIdentifier`
//! (`smithy_query(query="shape",shape="InvestigationGroupIdentifier")`:
//! `^(?:[\-_A-Za-z0-9]{1,512}|arn:...:investigation-group\/[A-Za-z0-9]{16})$`) admits a
//! bare label beside the ARN, and the member's documentation offers it as a second
//! address ("Specify either the name or the ARN of the investigation group …"), so such
//! a label passes the constraint walk and reaches the handler — where it resolves
//! nothing, which is the behavior the recording of this service shows.
//!
//! Rows differ along the LABEL a call is addressed by, spanning what the bare-label
//! class admits: both of its published length bounds (1 and 512), its character classes
//! (hyphen, underscore, digits), its case (a name's own spelling and another casing of
//! it), a label shaped like a 16-character group id, the id segment of the group's own
//! ARN, and a label no group carries — and each row is driven through EVERY operation
//! that takes an `{identifier}`, with the group's own ARN as the control that each of
//! those operations serves the record the label did not reach.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// A role ARN that satisfies the modelled `RoleArn` (len 20..2048, `^arn:.*$`).
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/AIOpsAssistantRole";

/// A second role ARN, so an update applied through the ARN is visible in the record.
const OTHER_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/AIOpsAssistantRoleTwo";

/// A policy document the policy operations attach and read back.
const POLICY: &str = r#"{"Version":"2012-10-17","Sid":"addressed-by-arn"}"#;

/// The error code this service answers an identifier that resolves no group with
/// (`smithy_query(query="shape",shape="ResourceNotFoundException")`: `@httpError 404`).
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The sentence that 404 carries, as the recorded responses word it: entirely fixed
/// text, naming the modelled resource that does not exist and nothing the request
/// carried.
const GROUP_ABSENT: &str = "InvestigationGroup does not exist.";

/// Real AWS Regions, one per row that needs a group of its own: an account holds one
/// investigation group per Region.
const REGIONS: &[&str] = &[
    "us-west-2",
    "us-east-1",
    "eu-central-1",
    "ap-southeast-4",
    "us-gov-west-1",
    "ca-central-1",
    "eu-west-3",
    "sa-east-1",
    "ap-northeast-3",
];

/// The Region row `n` signs for; past [`REGIONS`] a synthetic name inside what a SigV4
/// credential scope admits (`[a-zA-Z0-9-]`).
fn region(n: usize) -> String {
    REGIONS
        .get(n)
        .map_or_else(|| format!("region-{n:04}"), |name| (*name).to_string())
}

/// One emulator with an empty store, mounted exactly as the router mounts it.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_aiops_aiops::EmulatedService::new(
        engine,
    ));
    router
}

/// A request signed for `aiops` in `region`, the signal the router routes on and the
/// handlers read the request's Region from.
fn request(
    region: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> http::Request<bytes::Bytes> {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("aiops.{region}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDAIOPSTEST/20260101/{region}/aiops/aws4_request, \
                 SignedHeaders=host, Signature=0000"
            ),
        );
    let payload = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            bytes::Bytes::from(serde_json::to_vec(value).expect("serialize the request body"))
        }
        None => bytes::Bytes::new(),
    };
    builder.body(payload).expect("a well-formed test request")
}

/// Status and parsed body of one call. An empty body reads as `Value::Null`.
async fn call_in(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let response = router.dispatch(request(region, method, uri, body)).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let raw = response.into_body();
    let mut parsed: Value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    // restJson1 carries the error shape in `__type`, and the framework also sets the
    // `x-amzn-errortype` header; fold the header in so one accessor reads either.
    if let (Some(error_type), Value::Object(map)) = (error_type, &mut parsed) {
        map.entry("__type")
            .or_insert_with(|| Value::String(error_type));
    }
    (status, parsed)
}

/// The modelled error shape a failed call reported.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        // An error `__type` may be namespaced (`com.amazonaws.aiops#Foo`).
        .rsplit('#')
        .next()
        .unwrap_or("<no __type>")
        .to_string()
}

/// The message a failed call reported.
fn message(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// Percent-encode everything a URI component may not carry literally — what an SDK does
/// for a non-greedy `@httpLabel` path segment.
fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// Create a group named `name` in `region` that must succeed, and answer its ARN.
async fn create_ok(router: &MultiServiceRouter, region: &str, name: &str) -> String {
    let (status, created) = call_in(
        router,
        region,
        "POST",
        "/investigationGroups",
        Some(&json!({ "name": name, "roleArn": ROLE_ARN })),
    )
    .await;
    assert_eq!(
        status, 201,
        "create {name:?} in {region}: expected 201, got {status} / {created:?}"
    );
    created
        .get("arn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("create {name:?} in {region}: response carried no arn, got {created:?}")
        })
        .to_string()
}

/// The id segment of a group ARN — itself a bare label the modelled identifier admits.
fn id_of(arn: &str) -> String {
    arn.rsplit('/')
        .next()
        .unwrap_or_else(|| panic!("a group ARN carries an id segment, got {arn:?}"))
        .to_string()
}

/// Every operation that addresses a group through `{identifier}`, as
/// `(name, method, uri template, body)`. The reporting ones come first so the ARN
/// control can drive the whole set in an order that ends with the delete.
fn identifier_operations() -> Vec<(&'static str, &'static str, &'static str, Option<Value>)> {
    vec![
        (
            "GetInvestigationGroup",
            "GET",
            "/investigationGroups/{}",
            None,
        ),
        (
            "GetInvestigationGroupPolicy",
            "GET",
            "/investigationGroups/{}/policy",
            None,
        ),
        (
            "PutInvestigationGroupPolicy",
            "POST",
            "/investigationGroups/{}/policy",
            Some(json!({ "policy": POLICY })),
        ),
        (
            "DeleteInvestigationGroupPolicy",
            "DELETE",
            "/investigationGroups/{}/policy",
            None,
        ),
        (
            "UpdateInvestigationGroup",
            "PATCH",
            "/investigationGroups/{}",
            Some(json!({ "roleArn": OTHER_ROLE_ARN })),
        ),
        (
            "DeleteInvestigationGroup",
            "DELETE",
            "/investigationGroups/{}",
            None,
        ),
    ]
}

/// One row: the group it creates, and the label every operation is then addressed by.
struct Row {
    /// How a failure names the row.
    case: &'static str,
    /// The `name` the row's group is created with. Inside the modelled `name`
    /// (`StringWithPatternAndLengthLimits`, len 1..512,
    /// `^[\-_A-Za-z0-9\[\]\(\)\{\}\.: ]+$`).
    name: String,
    /// The label the calls carry, from the group's name and its ARN. Every one of them
    /// is inside the identifier's bare-label alternative (`[\-_A-Za-z0-9]{1,512}`), so
    /// it passes the constraint walk and the answer is the resolver's.
    label: fn(&str, &str) -> String,
}

/// The rows, spanning the bare-label class: both published length bounds, its character
/// classes, its case, an id-shaped label, the group's own id segment, and a label no
/// group carries.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the group's own hyphenated lowercase name",
            name: "my-group".to_string(),
            label: |name, _| name.to_string(),
        },
        Row {
            case: "the group's own name, the shortest the label class admits",
            name: "a".to_string(),
            label: |name, _| name.to_string(),
        },
        Row {
            case: "the group's own name, the longest the label class admits",
            name: "n".repeat(512),
            label: |name, _| name.to_string(),
        },
        Row {
            case: "the group's own name with underscores and digits",
            name: "group_42_prod".to_string(),
            label: |name, _| name.to_string(),
        },
        Row {
            case: "the group's own mixed-case name",
            name: "MyGroupName".to_string(),
            label: |name, _| name.to_string(),
        },
        Row {
            case: "the group's name spelled in another case",
            name: "MyGroupName".to_string(),
            label: |name, _| name.to_lowercase(),
        },
        Row {
            case: "the group's own name, shaped like a group id",
            name: "AbCdEfGhIjKlMnOp".to_string(),
            label: |name, _| name.to_string(),
        },
        Row {
            case: "the id segment of the group's own ARN",
            name: "id-segment-probe".to_string(),
            label: |_, arn| id_of(arn),
        },
        Row {
            case: "a label no group carries",
            name: "label-probe".to_string(),
            label: |_, _| "no-such-group".to_string(),
        },
    ]
}

/// No bare label addresses a group on ANY operation that takes an `{identifier}` — the
/// group's own name included — while the group's ARN serves every one of them.
///
/// Each row creates its group in its own Region, drives all six operations through the
/// label (every one of which must answer the modelled 404 with the fixed sentence and
/// without echoing the identifier), checks the record is exactly as it was, and then
/// drives the same six through the ARN, which serves them: the read, the policy
/// round-trip, the update and finally the delete.
#[tokio::test]
async fn no_bare_label_addresses_a_group_on_any_identifier_operation() {
    for (index, Row { case, name, label }) in rows().into_iter().enumerate() {
        let router = emulator();
        let home = region(index);
        let arn = create_ok(&router, &home, &name).await;
        let label = label(&name, &arn);
        let by_arn = encode(&arn);

        let (status, created) = call_in(
            &router,
            &home,
            "GET",
            &format!("/investigationGroups/{by_arn}"),
            None,
        )
        .await;
        assert_eq!(
            (status, created.get("name").and_then(Value::as_str)),
            (200, Some(name.as_str())),
            "case {case:?}: the ARN must read the group back, got {status} / {created:?}"
        );

        for (operation, method, template, body) in identifier_operations() {
            let probe = format!("{operation} addressed by {case}");
            let (status, answer) = call_in(
                &router,
                &home,
                method,
                &template.replace("{}", &encode(&label)),
                body.as_ref(),
            )
            .await;
            assert_eq!(
                (status, error_code(&answer).as_str(), message(&answer)),
                (404, RESOURCE_NOT_FOUND, GROUP_ABSENT.to_string()),
                "case {probe:?}: expected 404 {RESOURCE_NOT_FOUND} {GROUP_ABSENT:?}, \
                 got {status} / {answer:?}"
            );
            // The sentence is fixed text, so it carries nothing of the request. A label
            // short enough to occur inside ordinary words is exempt from the check: it
            // would match the sentence's own letters rather than an echo.
            assert!(
                label.len() < 4 || !message(&answer).contains(&label),
                "case {probe:?}: the message must not echo the identifier {label:?}, \
                 got {answer:?}"
            );
        }

        // None of those calls reached the record: it reads back byte for byte, with the
        // role it was created with and no policy attached.
        let (status, after) = call_in(
            &router,
            &home,
            "GET",
            &format!("/investigationGroups/{by_arn}"),
            None,
        )
        .await;
        assert_eq!(
            (status, &after),
            (200, &created),
            "case {case:?}: the refused calls must leave the record as it was, \
             got {status} / {after:?}"
        );
        let (status, policy) = call_in(
            &router,
            &home,
            "GET",
            &format!("/investigationGroups/{by_arn}/policy"),
            None,
        )
        .await;
        assert_eq!(
            (status, error_code(&policy).as_str()),
            (404, RESOURCE_NOT_FOUND),
            "case {case:?}: the refused put must have attached no policy, \
             got {status} / {policy:?}"
        );

        // The control: addressed by the ARN, every one of those six operations serves
        // the call — so the 404s above are about the identifier form and nothing else.
        let (status, put) = call_in(
            &router,
            &home,
            "POST",
            &format!("/investigationGroups/{by_arn}/policy"),
            Some(&json!({ "policy": POLICY })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a policy put addressed by the ARN must succeed, \
             got {status} / {put:?}"
        );
        let (status, stored) = call_in(
            &router,
            &home,
            "GET",
            &format!("/investigationGroups/{by_arn}/policy"),
            None,
        )
        .await;
        assert_eq!(
            (
                status,
                stored.get("policy").and_then(Value::as_str),
                stored.get("investigationGroupArn").and_then(Value::as_str)
            ),
            (200, Some(POLICY), Some(arn.as_str())),
            "case {case:?}: the stored document must read back through the ARN, \
             got {status} / {stored:?}"
        );
        let (status, removed) = call_in(
            &router,
            &home,
            "DELETE",
            &format!("/investigationGroups/{by_arn}/policy"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a policy delete addressed by the ARN must succeed, \
             got {status} / {removed:?}"
        );
        let (status, updated) = call_in(
            &router,
            &home,
            "PATCH",
            &format!("/investigationGroups/{by_arn}"),
            Some(&json!({ "roleArn": OTHER_ROLE_ARN })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: an update addressed by the ARN must succeed, \
             got {status} / {updated:?}"
        );
        let (status, patched) = call_in(
            &router,
            &home,
            "GET",
            &format!("/investigationGroups/{by_arn}"),
            None,
        )
        .await;
        assert_eq!(
            (status, patched.get("roleArn").and_then(Value::as_str)),
            (200, Some(OTHER_ROLE_ARN)),
            "case {case:?}: the update addressed by the ARN must reach the record, \
             got {status} / {patched:?}"
        );
        let (status, deleted) = call_in(
            &router,
            &home,
            "DELETE",
            &format!("/investigationGroups/{by_arn}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a delete addressed by the ARN must succeed, \
             got {status} / {deleted:?}"
        );
        let (status, gone) = call_in(
            &router,
            &home,
            "GET",
            &format!("/investigationGroups/{by_arn}"),
            None,
        )
        .await;
        assert_eq!(
            (status, error_code(&gone).as_str(), message(&gone)),
            (404, RESOURCE_NOT_FOUND, GROUP_ABSENT.to_string()),
            "case {case:?}: the deleted group's ARN must address nothing, \
             got {status} / {gone:?}"
        );
    }
}

/// A group's name is STORED and reported — `ListInvestigationGroups` pairs it with the
/// ARN — it simply is not an address: the refused lookups through it change nothing a
/// later caller sees, and the Region's group slot is still taken.
#[tokio::test]
async fn a_name_is_reported_by_the_listing_without_becoming_an_address() {
    let router = emulator();
    let home = region(0);
    let name = "listed-but-not-addressable";
    let arn = create_ok(&router, &home, name).await;

    let (status, first) = call_in(
        &router,
        &home,
        "GET",
        &format!("/investigationGroups/{}", encode(&arn)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "the ARN must read the group, got {status} / {first:?}"
    );

    // Refused reads through the name, each interleaved with a read through the ARN,
    // which must report the identical record every time.
    for round in 0..2 {
        let (status, refused) = call_in(
            &router,
            &home,
            "GET",
            &format!("/investigationGroups/{}", encode(name)),
            None,
        )
        .await;
        assert_eq!(
            (status, error_code(&refused).as_str(), message(&refused)),
            (404, RESOURCE_NOT_FOUND, GROUP_ABSENT.to_string()),
            "case round {round}: the name must resolve nothing, got {status} / {refused:?}"
        );
        let (status, again) = call_in(
            &router,
            &home,
            "GET",
            &format!("/investigationGroups/{}", encode(&arn)),
            None,
        )
        .await;
        assert_eq!(
            (status, &again),
            (200, &first),
            "case round {round}: a read through the ARN must report the identical record, \
             got {status} / {again:?}"
        );
    }

    // The listing still pairs the stored name with the ARN that addresses it.
    let (status, listing) = call_in(&router, &home, "GET", "/investigationGroups", None).await;
    let listed: Vec<(&str, &str)> = listing
        .get("investigationGroups")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("no investigationGroups in {listing:?}"))
        .iter()
        .filter_map(|item| {
            Some((
                item.get("name").and_then(Value::as_str)?,
                item.get("arn").and_then(Value::as_str)?,
            ))
        })
        .collect();
    assert_eq!(
        (status, listed.as_slice()),
        (200, [(name, arn.as_str())].as_slice()),
        "the listing must pair the stored name with its ARN, got {status} / {listing:?}"
    );

    // And the Region's single group slot is still taken, so no refused read reclaimed
    // the record.
    let (status, refused) = call_in(
        &router,
        &home,
        "POST",
        "/investigationGroups",
        Some(&json!({ "name": "one-group-too-many", "roleArn": ROLE_ARN })),
    )
    .await;
    assert_eq!(
        (status, error_code(&refused).as_str()),
        (402, "ServiceQuotaExceededException"),
        "the Region must still hold its one group, got {status} / {refused:?}"
    );
}

/// The ARN addresses the record that carries it NOW: once a group is deleted its ARN
/// addresses nothing, and a group created afterwards with the SAME name is a new record
/// with a new ARN — which the new ARN addresses, while the old ARN and the reused name
/// address nothing.
#[tokio::test]
async fn the_arn_addresses_the_record_that_carries_it_now() {
    // Rows differ along the reused name: a hyphenated label, a mixed-case label, and the
    // shortest label the class admits.
    for (index, name) in ["recreated-group", "RecreatedGroup", "r"]
        .into_iter()
        .enumerate()
    {
        let router = emulator();
        let home = region(index);
        let first = create_ok(&router, &home, name).await;

        let (status, deleted) = call_in(
            &router,
            &home,
            "DELETE",
            &format!("/investigationGroups/{}", encode(&first)),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {name:?}: a delete addressed by the ARN must succeed, \
             got {status} / {deleted:?}"
        );

        let second = create_ok(&router, &home, name).await;
        assert_ne!(
            second, first,
            "case {name:?}: the group created after the delete is a new resource, \
             got the old ARN {second}"
        );

        let (status, body) = call_in(
            &router,
            &home,
            "GET",
            &format!("/investigationGroups/{}", encode(&second)),
            None,
        )
        .await;
        assert_eq!(
            (status, body.get("name").and_then(Value::as_str)),
            (200, Some(name)),
            "case {name:?}: the new ARN must address the new record, got {status} / {body:?}"
        );
        for (form, identifier) in [("the old ARN", first.as_str()), ("the reused name", name)] {
            let (status, absent) = call_in(
                &router,
                &home,
                "GET",
                &format!("/investigationGroups/{}", encode(identifier)),
                None,
            )
            .await;
            assert_eq!(
                (status, error_code(&absent).as_str(), message(&absent)),
                (404, RESOURCE_NOT_FOUND, GROUP_ABSENT.to_string()),
                "case {name:?}: {form} must address nothing, got {status} / {absent:?}"
            );
        }
    }
}
