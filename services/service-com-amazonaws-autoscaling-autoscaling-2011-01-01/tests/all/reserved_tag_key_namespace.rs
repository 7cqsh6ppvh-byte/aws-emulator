// SPDX-License-Identifier: CC0-1.0

//! The tag keys a CALLER may own, and what a request naming one of the service's own is
//! answered — driven end to end over the wire this service speaks (`awsQuery`).
//!
//! RULE: the `aws:` key prefix is the namespace Amazon EC2 Auto Scaling writes its OWN tags
//! of a group in (`aws:autoscaling:groupName` is one of them), so a request that would create
//! a group tag under that prefix is refused HTTP 400 `ValidationError` naming the key it
//! asked for, and nothing of the request is applied — whichever writer of a group's tags
//! carried it, and however many keys of the caller's own travelled beside it.
//!
//! The consequences the rule has for the rest of the account follow from that one refusal:
//!
//! * a create carrying such a tag leaves NO group behind, so the account-wide tag read
//!   reports no tag of it and a teardown of that name is refused as a name no group answers
//!   to;
//! * a tag write carrying such a tag leaves the group's tags exactly as they were.
//!
//! The rows differ along what the rule generalises over: WHERE the prefix sits in the key
//! (the whole key, a key of the service's own namespace, a key that merely contains the text,
//! a key that begins with its letters but not the colon), the CASE the prefix is spelled in,
//! the FORM of the suffix, HOW MANY keys the request carries beside it, and WHICH writer
//! carries it.
//!
//! The OTHER half of the rule is the tags AWS sets from INSIDE itself: the service that owns
//! such a tag writes it through no public API at all, which is how a group a CloudFormation
//! stack provisioned carries the records that service keeps of every resource it provisions.
//! In this emulator one service reaches another only over the in-process callback, so a
//! request arriving on that path may carry a reserved key — the path the framework's callback
//! transport stamps (`smithy_server_runtime::CallbackRecursionDepth`), which is a request
//! EXTENSION and therefore cannot arrive from a socket.

use smithy_server_runtime::{CallbackRecursionDepth, MultiServiceRouter};

use crate::support::{
    borrowed, element_or_absent, emulator, form_encode, p, query, tag_value, tag_values,
    xml_unescape, REGION,
};

/// The launch template every group here launches from, seeded by the harness.
const LAUNCH_SOURCE: (&str, &str) = ("LaunchTemplate.LaunchTemplateName", "lt-1");

/// The code Amazon EC2 Auto Scaling answers a request whose values it cannot use.
const VALIDATION_ERROR: &str = "ValidationError";

/// One row: the case, the tag keys one request states, and the key the refusal must name —
/// empty where every key is one the caller may own.
struct Row {
    case: &'static str,
    keys: &'static [&'static str],
    refused_key: &'static str,
}

/// The rows. The reserved keys are suffixes the trace that found this did not carry, plus the
/// prefix on its own and one of the service's own tags.
const ROWS: &[Row] = &[
    Row {
        case: "a key of the caller's own",
        keys: &["costcenter"],
        refused_key: "",
    },
    Row {
        case: "several keys of the caller's own",
        keys: &["costcenter", "owner", "stage"],
        refused_key: "",
    },
    Row {
        case: "a key that merely begins with the reserved letters",
        keys: &["awsome"],
        refused_key: "",
    },
    Row {
        case: "a key carrying the reserved text anywhere but at its start",
        keys: &["team:aws:owner"],
        refused_key: "",
    },
    Row {
        case: "a key in the reserved namespace",
        keys: &["aws:costcenter"],
        refused_key: "aws:costcenter",
    },
    Row {
        case: "the reserved prefix in another case",
        keys: &["AWS:costcenter"],
        refused_key: "AWS:costcenter",
    },
    Row {
        case: "the reserved prefix on its own",
        keys: &["aws:"],
        refused_key: "aws:",
    },
    Row {
        case: "a tag of the service's own namespace",
        keys: &["aws:autoscaling:groupName"],
        refused_key: "aws:autoscaling:groupName",
    },
    Row {
        case: "a reserved key behind a key of the caller's own",
        keys: &["owner", "aws:stage"],
        refused_key: "aws:stage",
    },
    Row {
        case: "a reserved key ahead of two of the caller's own",
        keys: &["aws:owner", "stage", "costcenter"],
        refused_key: "aws:owner",
    },
];

/// The sentence AWS refuses a tag in the reserved namespace with, written out here rather
/// than imported, so a wrong constant in the implementation cannot make this suite pass.
fn reserved_key_message(key: &str) -> String {
    format!("Your account is not allowed to create tag {key}")
}

/// The `(code, message)` of a refusal, the message unescaped as it was worded.
fn refusal(body: &str) -> (String, String) {
    (
        tag_value(body, "Code"),
        xml_unescape(&tag_value(body, "Message")),
    )
}

/// The tag parameters one row states for the group `group`, under `prefix` — the member the
/// writer carries its tags in.
fn tags(prefix: &str, group: &str, row: &Row, with_resource: bool) -> Vec<(String, String)> {
    let mut params = Vec::new();
    for (index, key) in row.keys.iter().enumerate() {
        let member = format!("{prefix}.member.{}", index + 1);
        params.push(p(&format!("{member}.Key"), *key));
        params.push(p(&format!("{member}.Value"), "web"));
        if with_resource {
            params.push(p(&format!("{member}.ResourceId"), group));
            params.push(p(&format!("{member}.ResourceType"), "auto-scaling-group"));
        }
    }
    params
}

/// The keys the account-wide tag read reports for the group `group`, in the order it reports
/// them.
async fn described_tag_keys(router: &MultiServiceRouter, group: &str, case: &str) -> Vec<String> {
    let (status, body) = query(
        router,
        "DescribeTags",
        &[
            ("Filters.member.1.Name", "auto-scaling-group"),
            ("Filters.member.1.Values.member.1", group),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeTags must answer 200, got {status}: {body}"
    );
    tag_values(&body, "Key")
}

/// RULE, at the create that carries a group's first tags: a reserved key refuses the create
/// whole, so neither the group nor any of its tags exists and the teardown of that name is
/// refused as an absent group.
#[tokio::test]
async fn a_create_carrying_a_reserved_tag_key_leaves_no_group() {
    for row in ROWS {
        let case = row.case;
        let (router, _engine) = emulator();
        let group = "asg-reserved-tag-create";
        let mut params = vec![
            p("AutoScalingGroupName", group),
            p(LAUNCH_SOURCE.0, LAUNCH_SOURCE.1),
            p("MinSize", "0"),
            p("MaxSize", "1"),
            p("DesiredCapacity", "0"),
            p("AvailabilityZones.member.1", "us-west-2a"),
        ];
        params.extend(tags("Tags", group, row, false));

        let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;
        if row.refused_key.is_empty() {
            assert_eq!(
                status, 200,
                "case {case:?}: a create whose tag keys are the caller's own must be served, \
                 got {status}: {body}"
            );
            let reported = described_tag_keys(&router, group, case).await;
            let expected: Vec<String> = {
                let mut keys: Vec<String> =
                    row.keys.iter().map(|key| (*key).to_string()).collect();
                keys.sort();
                keys
            };
            let mut reported_sorted = reported.clone();
            reported_sorted.sort();
            assert_eq!(
                reported_sorted, expected,
                "case {case:?}: the created group must carry the tags the create stated, got \
                 {reported:?}"
            );
            continue;
        }

        assert_eq!(
            status, 400,
            "case {case:?}: a create carrying a reserved tag key must be refused, got \
             {status}: {body}"
        );
        let answered = refusal(&body);
        assert_eq!(
            (answered.0.as_str(), answered.1.as_str()),
            (
                VALIDATION_ERROR,
                reserved_key_message(row.refused_key).as_str()
            ),
            "case {case:?}: expected this rule's refusal, got {answered:?} with {body}"
        );
        assert!(
            described_tag_keys(&router, group, case).await.is_empty(),
            "case {case:?}: the refused create must leave no tag of the group behind"
        );

        // The group was never created, so the teardown of that name is refused as a name no
        // group answers to rather than deleting a group that cannot exist.
        let (status, body) = query(
            &router,
            "DeleteAutoScalingGroup",
            &[("AutoScalingGroupName", group)],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: deleting the group the refused create never made must be refused, \
             got {status}: {body}"
        );
        let answered = refusal(&body);
        assert_eq!(
            answered.0, VALIDATION_ERROR,
            "case {case:?}: expected the ValidationError code, got {answered:?} with {body}"
        );
    }
}

/// RULE, at the other writer of a group's tags: the same key is refused there, and the
/// group's tags are left exactly as they were.
#[tokio::test]
async fn a_tag_write_carrying_a_reserved_tag_key_changes_nothing() {
    for row in ROWS {
        let case = row.case;
        let (router, _engine) = emulator();
        let group = "asg-reserved-tag-write";
        let (status, body) = query(
            &router,
            "CreateAutoScalingGroup",
            &[
                ("AutoScalingGroupName", group),
                LAUNCH_SOURCE,
                ("MinSize", "0"),
                ("MaxSize", "1"),
                ("DesiredCapacity", "0"),
                ("AvailabilityZones.member.1", "us-west-2a"),
                ("Tags.member.1.Key", "standing"),
                ("Tags.member.1.Value", "web"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the group the write addresses must be created, got {status}: {body}"
        );

        let mut params = Vec::new();
        params.extend(tags("Tags", group, row, true));
        let (status, body) = query(&router, "CreateOrUpdateTags", &borrowed(&params)).await;
        let reported = described_tag_keys(&router, group, case).await;
        if row.refused_key.is_empty() {
            assert_eq!(
                status, 200,
                "case {case:?}: a write whose tag keys are the caller's own must be served, got \
                 {status}: {body}"
            );
            for key in row.keys {
                assert!(
                    reported.contains(&(*key).to_string()),
                    "case {case:?}: the written key {key:?} must be reported, got {reported:?}"
                );
            }
            continue;
        }
        assert_eq!(
            status, 400,
            "case {case:?}: a write carrying a reserved tag key must be refused, got {status}: \
             {body}"
        );
        let answered = refusal(&body);
        assert_eq!(
            (answered.0.as_str(), answered.1.as_str()),
            (
                VALIDATION_ERROR,
                reserved_key_message(row.refused_key).as_str()
            ),
            "case {case:?}: expected this rule's refusal, got {answered:?} with {body}"
        );
        assert_eq!(
            reported,
            vec!["standing".to_string()],
            "case {case:?}: the refused write must leave the group's tags as they were, got \
             {reported:?}"
        );
    }
}

/// POST one awsQuery action the way another emulated service's in-process call arrives: the
/// same request a client makes, carrying the [`CallbackRecursionDepth`] extension the
/// framework's callback transport stamps on every in-process call — the one thing about a
/// request a client cannot choose for itself.
async fn in_process_query(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2011-01-01");
    for (key, value) in params {
        body.push('&');
        body.push_str(key);
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://autoscaling.{REGION}.amazonaws.com/"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20240101/{REGION}/autoscaling/\
                 aws4_request, SignedHeaders=host, Signature=abc"
            ),
        )
        .extension(CallbackRecursionDepth(1))
        .body(bytes::Bytes::from(body))
        .expect("a valid request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    (status, text)
}

/// RULE, the OTHER half: the tags AWS sets from inside itself travel. A create another
/// emulated service makes in-process may carry a reserved key, and every later read of the
/// group reports it beside the caller's own tags.
#[tokio::test]
async fn an_in_process_create_carries_the_tags_the_service_sets_itself() {
    for row in ROWS {
        let case = row.case;
        let (router, _engine) = emulator();
        let group = "asg-reserved-tag-in-process";
        let mut params = vec![
            p("AutoScalingGroupName", group),
            p(LAUNCH_SOURCE.0, LAUNCH_SOURCE.1),
            p("MinSize", "0"),
            p("MaxSize", "1"),
            p("DesiredCapacity", "0"),
            p("AvailabilityZones.member.1", "us-west-2a"),
        ];
        params.extend(tags("Tags", group, row, false));

        let (status, body) =
            in_process_query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a create another service made in-process must carry every tag it \
             states, got {status}: {body}"
        );
        let reported = described_tag_keys(&router, group, case).await;
        for key in row.keys {
            assert!(
                reported.contains(&(*key).to_string()),
                "case {case:?}: the group must carry the key {key:?} the in-process create \
                 stated, got {reported:?}"
            );
        }
    }
}

/// RULE, read from the group's own side: a group the create was refused for is not there to
/// read at all, so the group read reports nothing under that name.
#[tokio::test]
async fn the_group_a_refused_create_named_is_not_readable() {
    let (router, _engine) = emulator();
    let group = "asg-reserved-tag-absent";
    let (status, body) = query(
        &router,
        "CreateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", group),
            LAUNCH_SOURCE,
            ("MinSize", "0"),
            ("MaxSize", "1"),
            ("DesiredCapacity", "0"),
            ("AvailabilityZones.member.1", "us-west-2a"),
            ("Tags.member.1.Key", "aws:owner"),
            ("Tags.member.1.Value", "web"),
        ],
    )
    .await;
    assert_eq!(
        status, 400,
        "a create carrying a reserved tag key must be refused, got {status}: {body}"
    );

    let (status, body) = query(
        &router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    )
    .await;
    assert_eq!(
        status, 200,
        "DescribeAutoScalingGroups must answer 200, got {status}: {body}"
    );
    assert!(
        tag_values(&body, "AutoScalingGroupName").is_empty(),
        "the refused create must leave no group to read, got {body}"
    );
    assert_eq!(
        element_or_absent(&body, "AutoScalingGroupName"),
        None,
        "the refused create must leave no group to read, got {body}"
    );
}
