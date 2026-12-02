// SPDX-License-Identifier: CC0-1.0

//! What an Application Load Balancer MATCHES a request against, end to end over the wire.
//!
//! Two rules of the data plane are pinned here, over the deployment this suite writes
//! through the control plane's own operations:
//!
//! 1. **An `http-header` and a `query-string` condition are met without regard to CASE, while
//!    a `path-pattern` condition is met only by an exactly equal path.** Each field documents
//!    the comparison it is met under: the strings an HTTP header condition and a query-string
//!    condition compare are "case insensitive", a path pattern's "comparison is case
//!    sensitive" (documented ALB rule condition types). So a condition value written in one
//!    case matches the same header value, query-string key or query-string value written in
//!    another, whichever side of the comparison the capital letters are on, and the values
//!    written as regular expressions beside them are read the same way.
//!
//! 2. **A request target is matched as the path its DOT SEGMENTS resolve to.** The load
//!    balancer normalizes the target before any rule is evaluated, so `/static/../admin` is
//!    the request for `/admin` and the rule written for `/admin` serves it (RFC 3986 §5.2.4's
//!    resolution, which is what a URI reference carries wherever one is read). A `..` above the
//!    root resolves to the root, and nothing else of the target is rewritten.
//!
//! The rows span what each rule generalises over: the matching value in the configured case,
//! in upper case, in mixed case and with the capitals on the CONFIGURED side; a value that
//! differs beyond case; the key and the value of a query-string pair separately and a pair
//! that names a value alone; a header matched by a regular expression; and, for the target,
//! each spelling and position of a dot segment beside the ordinary paths that resolve to
//! themselves.
//!
//! Every request is sent as a client of the published `DNSName` sends it — no credential —
//! and the last case is exchanged over a REAL connection to that published address, because
//! the request target the dot-segment rows are about is written by the CLIENT: the bytes of a
//! request line exist only on the connection it was dialled on.

use std::time::{Duration, SystemTime};

use crate::alb_data_plane::{
    add_rule, create_load_balancer, fixed_response, path_pattern, send, settle,
};
use crate::alb_desync_mitigation_and_forwarded_for::raw_exchange;
use crate::provisioning_loop::{action, call, emulator, p};

/// The body the listener's DEFAULT action answers with: what a request no rule matches gets.
const DEFAULT_BODY: &str = "DEFAULT";

/// One request table row: what the client sent, and what the load balancer must answer.
struct Row {
    case: &'static str,
    target: &'static str,
    headers: &'static [(&'static str, &'static str)],
    status: u16,
    body: &'static str,
}

/// A row asserting the answer to a plain GET of `target`.
fn row(case: &'static str, target: &'static str, status: u16, body: &'static str) -> Row {
    Row {
        case,
        target,
        headers: &[],
        status,
        body,
    }
}

/// The deployment every row is answered by: one HTTP:80 listener whose default action is a
/// fixed 404, and one rule per condition this suite is about.
async fn deployment() -> (smithy_server_runtime::MultiServiceRouter, String) {
    let (router, engine) = emulator();
    let (lb_arn, dns_name) = create_load_balancer(&router, "cond-case-alb").await;

    let mut form = action("CreateListener");
    form.push(p("LoadBalancerArn", &lb_arn));
    form.push(p("Protocol", "HTTP"));
    form.push(p("Port", "80"));
    form.push(p("DefaultActions.member.1.Type", "fixed-response"));
    form.push(p(
        "DefaultActions.member.1.FixedResponseConfig.StatusCode",
        "404",
    ));
    form.push(p(
        "DefaultActions.member.1.FixedResponseConfig.MessageBody",
        DEFAULT_BODY,
    ));
    let created = call(&router, &form).await;
    let listener_arn = created
        .text("ListenerArn")
        .unwrap_or_else(|| panic!("setup: no ListenerArn in {}", created.body));

    // A header condition whose value is written in lower case.
    let mut fields = vec![
        p("Conditions.member.1.Field", "http-header"),
        p("Conditions.member.1.HttpHeaderConfig.HttpHeaderName", "X-Env"),
        p("Conditions.member.1.HttpHeaderConfig.Values.member.1", "prod"),
    ];
    fields.extend(fixed_response("200", "BY-HEADER", None));
    add_rule(&router, "http-header prod", &listener_arn, 10, &fields).await;

    // A header condition whose value is written in UPPER case, so the folding is pinned with
    // the capitals on the configured side as well.
    let mut fields = vec![
        p("Conditions.member.1.Field", "http-header"),
        p(
            "Conditions.member.1.HttpHeaderConfig.HttpHeaderName",
            "X-Tier",
        ),
        p("Conditions.member.1.HttpHeaderConfig.Values.member.1", "GOLD"),
    ];
    fields.extend(fixed_response("200", "BY-TIER", None));
    add_rule(&router, "http-header GOLD", &listener_arn, 15, &fields).await;

    // A header condition written as a regular expression, which is read under the same
    // comparison as the wildcard values beside it.
    let mut fields = vec![
        p("Conditions.member.1.Field", "http-header"),
        p(
            "Conditions.member.1.HttpHeaderConfig.HttpHeaderName",
            "X-Region",
        ),
        p(
            "Conditions.member.1.HttpHeaderConfig.RegexValues.member.1",
            "^prod-[0-9]+$",
        ),
    ];
    fields.extend(fixed_response("200", "BY-HEADER-REGEX", None));
    add_rule(&router, "http-header regex", &listener_arn, 20, &fields).await;

    // A query-string pair: both halves are compared without regard to case.
    let mut fields = vec![
        p("Conditions.member.1.Field", "query-string"),
        p(
            "Conditions.member.1.QueryStringConfig.Values.member.1.Key",
            "version",
        ),
        p(
            "Conditions.member.1.QueryStringConfig.Values.member.1.Value",
            "v1",
        ),
    ];
    fields.extend(fixed_response("200", "BY-QUERY", None));
    add_rule(&router, "query-string version=v1", &listener_arn, 30, &fields).await;

    // A query-string entry naming a VALUE alone, written in upper case: it matches on the
    // value whatever key carries it, and whatever case either side is written in.
    let mut fields = vec![
        p("Conditions.member.1.Field", "query-string"),
        p(
            "Conditions.member.1.QueryStringConfig.Values.member.1.Value",
            "ALPHA",
        ),
    ];
    fields.extend(fixed_response("200", "BY-VALUE", None));
    add_rule(&router, "query-string ALPHA", &listener_arn, 40, &fields).await;

    // The path conditions: one the dot-segment rows resolve onto, and one written in mixed
    // case, which only an exactly equal path meets.
    let mut fields = path_pattern("/admin");
    fields.extend(fixed_response("403", "ADMIN", None));
    add_rule(&router, "path /admin", &listener_arn, 50, &fields).await;

    let mut fields = path_pattern("/Mixed/Case");
    fields.extend(fixed_response("200", "EXACT", None));
    add_rule(&router, "path /Mixed/Case", &listener_arn, 60, &fields).await;

    // The clock-owed move to `active`, placed rather than slept for.
    settle(&engine, &lb_arn, SystemTime::now() - Duration::from_secs(1));
    (router, dns_name)
}

/// RULE: an `http-header` condition is met without regard to the case of its values, and so
/// is a `query-string` condition on either half of its pairs; a `path-pattern` condition is
/// met only by an equal path.
#[tokio::test]
async fn header_and_query_string_conditions_are_met_without_regard_to_case() {
    let (router, dns_name) = deployment().await;
    let rows: &[Row] = &[
        // The header value, in each case a client can send it in.
        Row {
            headers: &[("X-Env", "prod")],
            ..row("the configured case", "/h", 200, "BY-HEADER")
        },
        Row {
            headers: &[("X-Env", "PROD")],
            ..row("the value in upper case", "/h", 200, "BY-HEADER")
        },
        Row {
            headers: &[("X-Env", "PrOd")],
            ..row("the value in mixed case", "/h", 200, "BY-HEADER")
        },
        Row {
            headers: &[("x-env", "PROD")],
            ..row("the header name in another case too", "/h", 200, "BY-HEADER")
        },
        Row {
            headers: &[("X-Env", "staging")],
            ..row("a value that differs beyond case", "/h", 404, DEFAULT_BODY)
        },
        Row {
            headers: &[("X-Env", "prodigy")],
            ..row("a value the pattern does not cover", "/h", 404, DEFAULT_BODY)
        },
        // The capitals on the CONFIGURED side: the comparison is not a fold of one side.
        Row {
            headers: &[("X-Tier", "gold")],
            ..row("a lower-case value against an upper-case condition", "/t", 200, "BY-TIER")
        },
        Row {
            headers: &[("X-Tier", "GOLD")],
            ..row("the configured case again", "/t", 200, "BY-TIER")
        },
        Row {
            headers: &[("X-Tier", "silver")],
            ..row("another tier", "/t", 404, DEFAULT_BODY)
        },
        // The same comparison for a header matched by a regular expression.
        Row {
            headers: &[("X-Region", "PROD-1")],
            ..row("an upper-case value against an expression", "/r", 200, "BY-HEADER-REGEX")
        },
        Row {
            headers: &[("X-Region", "prod-1")],
            ..row("the expression's own case", "/r", 200, "BY-HEADER-REGEX")
        },
        Row {
            headers: &[("X-Region", "test-1")],
            ..row("a value the expression does not match", "/r", 404, DEFAULT_BODY)
        },
        // The query string: the key, the value, and both at once.
        row("the configured case", "/q?version=v1", 200, "BY-QUERY"),
        row("the value in upper case", "/q?version=V1", 200, "BY-QUERY"),
        row("the key in upper case", "/q?VERSION=v1", 200, "BY-QUERY"),
        row("both in mixed case", "/q?Version=V1", 200, "BY-QUERY"),
        row("a value that differs beyond case", "/q?version=v2", 404, DEFAULT_BODY),
        row("a key that differs beyond case", "/q?release=v1", 404, DEFAULT_BODY),
        // The entry naming a value alone matches under any key, in any case.
        row("a value-only entry, lower case", "/v?channel=alpha", 200, "BY-VALUE"),
        row("a value-only entry, configured case", "/v?x=ALPHA", 200, "BY-VALUE"),
        row("a value-only entry, mixed case", "/v?x=AlPhA", 200, "BY-VALUE"),
        row("another value entirely", "/v?x=beta", 404, DEFAULT_BODY),
        // And the path, which is met only by an equal path.
        row("the path pattern's own case", "/Mixed/Case", 200, "EXACT"),
        row("that path in lower case", "/mixed/case", 404, DEFAULT_BODY),
        row("that path in upper case", "/MIXED/CASE", 404, DEFAULT_BODY),
    ];
    for row in rows {
        let answered = send(&router, "GET", &dns_name, row.target, row.headers).await;
        assert_eq!(
            (answered.status, answered.body.as_str()),
            (row.status, row.body),
            "case {:?} ({} {:?} with {:?}): expected HTTP {} body {:?}, got {} {:?}",
            row.case,
            "GET",
            row.target,
            row.headers,
            row.status,
            row.body,
            answered.status,
            answered.body
        );
    }
}

/// RULE: a request target is matched as the path its dot segments resolve to.
#[tokio::test]
async fn a_request_target_is_matched_as_the_path_its_dot_segments_resolve_to() {
    let (router, dns_name) = deployment().await;
    let rows: &[Row] = &[
        row("the path itself", "/admin", 403, "ADMIN"),
        row("a parent segment ahead of it", "/static/../admin", 403, "ADMIN"),
        row("two parent segments", "/a/b/../../admin", 403, "ADMIN"),
        row("a current segment ahead of it", "/./admin", 403, "ADMIN"),
        row("a parent segment above the root", "/../admin", 403, "ADMIN"),
        // A dot segment at the END of a target denotes a directory, so the resolution leaves
        // the trailing separator behind it: that is a different path from the pattern.
        row("a parent segment at the end", "/admin/x/..", 404, DEFAULT_BODY),
        row(
            "a percent-encoded parent segment",
            "/static/%2e%2e/admin",
            403,
            "ADMIN",
        ),
        row("a segment that merely contains dots", "/a.b/admin", 404, DEFAULT_BODY),
        row("the resolved path of another rule", "/x/../Mixed/Case", 200, "EXACT"),
        row("a target that resolves onto no rule", "/admin/../other", 404, DEFAULT_BODY),
    ];
    for row in rows {
        let answered = send(&router, "GET", &dns_name, row.target, row.headers).await;
        assert_eq!(
            (answered.status, answered.body.as_str()),
            (row.status, row.body),
            "case {:?} (GET {:?}): expected HTTP {} body {:?}, got {} {:?}",
            row.case,
            row.target,
            row.status,
            row.body,
            answered.status,
            answered.body
        );
    }
}

/// RULE: the same resolution is applied to the target a CLIENT writes on the connection it
/// dialled — the published address serves the request the dot segments resolve to rather than
/// answering the client itself.
#[tokio::test]
async fn the_published_address_serves_the_resolved_target() {
    let (_router, dns_name) = deployment().await;
    for (case, target, status, body) in [
        ("the path itself", "/admin", 403_u16, "ADMIN"),
        ("a parent segment ahead of it", "/static/../admin", 403, "ADMIN"),
        ("a current segment ahead of it", "/./admin", 403, "ADMIN"),
        ("a target resolving onto no rule", "/static/../other", 404, DEFAULT_BODY),
    ] {
        let request = format!(
            "GET {target} HTTP/1.1\r\nHost: {dns_name}\r\nConnection: close\r\n\r\n"
        );
        let (answered, raw) = raw_exchange(case, &dns_name, &request).await;
        assert_eq!(
            answered, status,
            "case {case:?} (GET {target:?}): expected HTTP {status}, got {answered} answer {raw:?}"
        );
        assert!(
            raw.contains(body),
            "case {case:?} (GET {target:?}): expected the answer to carry {body:?}, got {raw:?}"
        );
    }
}
