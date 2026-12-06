// SPDX-License-Identifier: CC0-1.0

//! A DB proxy has to be created with a way to authenticate its clients.
//!
//! RULE: `CreateDBProxy` configures how clients authenticate through two members, and the
//! request cannot leave BOTH of them out — `DefaultAuthScheme` publishes the constraint "If you
//! don't specify DefaultAuthScheme or specify this parameter as NONE, you must specify the Auth
//! option" (`smithy_query(query="doc", shape="CreateDBProxyRequest",
//! member="DefaultAuthScheme")`; the values are `NONE | IAM_AUTH`). A create that names no `Auth`
//! entry while asking for no end-to-end IAM authentication is therefore a combination the request
//! cannot have: HTTP 400 with the Query API's `InvalidParameterCombination`, and nothing is left
//! behind — the name reports no proxy afterwards, so no endpoint of it is published either.
//! `ModifyDBProxy$DefaultAuthScheme` publishes no such constraint, so this is the create's rule.
//!
//! The rows differ along what the rule generalises over: whether the request names
//! `DefaultAuthScheme` at all and which value it names, how many `Auth` entries it carries and
//! what each one states (a scheme alone, a scheme with a secret, two entries), and the
//! `EngineFamily` behind the proxy — including the families whose wire this emulator opens a
//! listener for, so the refusal is asserted exactly where a served create would have published a
//! database-login endpoint.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{call, emulator, expect_error, expect_ok, text};

/// An IAM role ARN of the form `CreateDBProxy$RoleArn` takes.
const PROXY_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/rds-proxy";

/// A subnet id of the form `CreateDBProxy$VpcSubnetIds` takes.
const SUBNET_ID: &str = "subnet-0a1b2c3d";

/// A Secrets Manager secret ARN of the form `UserAuthConfig$SecretArn` takes.
const SECRET_ARN: &str = "arn:aws:secretsmanager:us-west-2:000000000000:secret:emu-proxy-auth";

/// The class a request whose members cannot hold together is refused with.
const INVALID_PARAMETER_COMBINATION: &str = "InvalidParameterCombination";

/// The sentence that refusal carries, written out here as the literal text the API answers: the
/// constraint `DefaultAuthScheme` publishes, which has no variable part.
const AUTH_REQUIRED: &str = "If you don't specify DefaultAuthScheme or specify this parameter as \
                             NONE, you must specify the Auth option.";

/// `CreateDBProxy` for `name`, with the authentication members `auth` states and nothing else
/// beyond the required ones.
async fn create_proxy(
    router: &MultiServiceRouter,
    name: &str,
    engine_family: &str,
    auth: &[(&str, &str)],
) -> (u16, String) {
    let mut params: Vec<(&str, &str)> = vec![
        ("DBProxyName", name),
        ("EngineFamily", engine_family),
        ("RoleArn", PROXY_ROLE_ARN),
        ("VpcSubnetIds.member.1", SUBNET_ID),
    ];
    params.extend_from_slice(auth);
    call(router, "CreateDBProxy", &params).await
}

/// One row: the case, the proxy it creates, the engine family behind it, and the authentication
/// members the request states.
type Row = (&'static str, &'static str, &'static str, &'static [(&'static str, &'static str)]);

/// RULE: a create that configures no client authentication at all is refused, and leaves no proxy
/// behind; every create that configures one is served.
#[tokio::test]
async fn a_proxy_create_that_configures_no_client_authentication_is_refused() {
    let router = emulator();

    let refused: [Row; 4] = [
        (
            "neither member stated at all",
            "emu-auth-none-mysql",
            "MYSQL",
            &[],
        ),
        (
            "the default scheme stated as NONE with no Auth entry",
            "emu-auth-scheme-none",
            "POSTGRESQL",
            &[("DefaultAuthScheme", "NONE")],
        ),
        (
            "neither member stated, on the family this emulator opens no listener for",
            "emu-auth-none-sqlserver",
            "SQLSERVER",
            &[],
        ),
        (
            "an Auth list sent with no entry in it",
            "emu-auth-empty-list",
            "MYSQL",
            &[("Auth", "")],
        ),
    ];

    for (case, proxy, engine_family, auth) in refused {
        let body = expect_error(
            case,
            create_proxy(&router, proxy, engine_family, auth).await,
            400,
            INVALID_PARAMETER_COMBINATION,
        );
        let message = text(&body, "Message");
        assert_eq!(
            message, AUTH_REQUIRED,
            "case {case:?}: expected {AUTH_REQUIRED:?}, got {message:?}"
        );
        // Nothing was left behind: the refused name reports no proxy, so nothing of it is
        // published for a client to reach.
        expect_error(
            case,
            call(&router, "DescribeDBProxies", &[("DBProxyName", proxy)]).await,
            404,
            "DBProxyNotFoundFault",
        );
    }

    let served: [Row; 5] = [
        (
            "end-to-end IAM authentication with no Auth entry",
            "emu-auth-iam",
            "MYSQL",
            &[("DefaultAuthScheme", "IAM_AUTH")],
        ),
        (
            "one Auth entry and no default scheme",
            "emu-auth-one-entry",
            "POSTGRESQL",
            &[
                ("Auth.member.1.AuthScheme", "SECRETS"),
                ("Auth.member.1.SecretArn", SECRET_ARN),
                ("Auth.member.1.IAMAuth", "DISABLED"),
            ],
        ),
        (
            "one Auth entry beside the NONE default scheme",
            "emu-auth-entry-and-none",
            "MYSQL",
            &[
                ("DefaultAuthScheme", "NONE"),
                ("Auth.member.1.AuthScheme", "SECRETS"),
                ("Auth.member.1.IAMAuth", "DISABLED"),
            ],
        ),
        (
            "two Auth entries",
            "emu-auth-two-entries",
            "SQLSERVER",
            &[
                ("Auth.member.1.AuthScheme", "SECRETS"),
                ("Auth.member.1.UserName", "emu_app"),
                ("Auth.member.2.AuthScheme", "SECRETS"),
                ("Auth.member.2.UserName", "emu_reporting"),
            ],
        ),
        (
            "end-to-end IAM authentication and an Auth entry together",
            "emu-auth-iam-and-entry",
            "POSTGRESQL",
            &[
                ("DefaultAuthScheme", "IAM_AUTH"),
                ("Auth.member.1.AuthScheme", "SECRETS"),
                ("Auth.member.1.IAMAuth", "REQUIRED"),
            ],
        ),
    ];

    for (case, proxy, engine_family, auth) in served {
        let created = expect_ok(case, create_proxy(&router, proxy, engine_family, auth).await);
        assert_eq!(
            text(&created, "DBProxyName"),
            proxy,
            "case {case:?}: expected the created proxy to be reported, got {created}"
        );
        // …and it really is stored, which is what makes the refusals above a statement about the
        // authentication members and not about the call.
        let reported = expect_ok(
            case,
            call(&router, "DescribeDBProxies", &[("DBProxyName", proxy)]).await,
        );
        assert_eq!(
            text(&reported, "DBProxyName"),
            proxy,
            "case {case:?}: expected the stored proxy to be reported, got {reported}"
        );
    }
}
