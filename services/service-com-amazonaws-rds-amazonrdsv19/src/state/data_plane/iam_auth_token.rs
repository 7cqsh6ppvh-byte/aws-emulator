// SPDX-License-Identifier: CC0-1.0

//! The AUTHENTICATION TOKEN an IAM-authenticated login presents to a DB instance's engine
//! endpoint in place of a password.
//!
//! IAM database authentication has two halves, and this is the endpoint's half. A client
//! generates a token for one endpoint, one port and one database user (the AWS SDKs'
//! `generate_db_auth_token`), which is a SigV4-presigned request to `connect` as that user:
//!
//! ```text
//! <host>:<port>/?Action=connect&DBUser=<user>&X-Amz-Algorithm=AWS4-HMAC-SHA256
//!   &X-Amz-Credential=<key>%2F<date>%2F<region>%2Frds-db%2Faws4_request
//!   &X-Amz-Date=<date>T<time>Z&X-Amz-Expires=<seconds>&X-Amz-SignedHeaders=host
//!   &X-Amz-Signature=<signature>
//! ```
//!
//! The engine's half is to admit a login that presents such a token AS the user it was
//! generated for — and only on the endpoint it was generated for, in the window it was
//! generated for. What this reads is therefore the token's own claims, each against the
//! endpoint the session arrived on:
//!
//! * `Action=connect`, which is the only action a token is generated for;
//! * `DBUser`, which must be the user the session is logging in as;
//! * the host and port, which must be this endpoint's published address — a token for
//!   another instance is not a credential for this one;
//! * the credential scope, which must name the `rds-db` signing service in this instance's
//!   own Region;
//! * `X-Amz-Date` and `X-Amz-Expires`, which bound the window: "the token has a lifetime of
//!   15 minutes" (Amazon RDS User Guide, IAM database authentication), so a token whose
//!   window has passed — or whose stated lifetime is longer than AWS issues — authenticates
//!   nothing;
//! * `X-Amz-Signature`, which must be a SigV4 signature — and, where this emulator can resolve
//!   the credential the token's scope names, must be THE signature that credential produces
//!   over the claims above ([`signature_binds`]): the signature is what binds them together, so
//!   a token whose `DBUser`, endpoint or window has been altered after it was signed
//!   authenticates nobody.
//!
//! The signature is recomputed with the SDK's own signer, over the request the token itself
//! states, so what is checked is the token as it stands. The one credential whose secret an
//! endpoint of this process can resolve is the key pair the emulator itself PUBLISHES — the
//! credential store's own secret accessor belongs to the framework, and neither the IAM store
//! nor the token service's store keeps secret material — so a token signed with any other
//! credential cannot be checked that way. Such a token is not admitted on its claims alone
//! either: the credential its scope names must be one THIS ACCOUNT has issued, which the caller
//! of this reading answers from the stores that hold them
//! ([`super::wire_session::IamLogin`], [`super::proxy_client_auth::ConnectAuthorizer`]). The
//! other half of the decision is the DATABASE's: the user must be a role of the instance that is
//! enabled for IAM authentication, which on PostgreSQL means a member of `rds_iam`
//! ([`super::pg_grants`]) — so a token alone admits nobody.

use std::time::{Duration, SystemTime};

/// The signing service name an RDS authentication token is signed for, which is the service
/// the token's credential scope names.
const TOKEN_SIGNING_SERVICE: &str = "rds-db";

/// The only action a token is generated for.
const TOKEN_ACTION: &str = "connect";

/// The algorithm a presigned SigV4 request names.
const SIGV4_ALGORITHM: &str = "AWS4-HMAC-SHA256";

/// The longest lifetime a token may state: "the token has a lifetime of 15 minutes".
const MAX_TOKEN_LIFETIME: Duration = Duration::from_secs(15 * 60);

/// How far ahead of this clock a token's signing instant may be: the skew AWS allows a
/// signed request, so a client whose clock runs slightly fast still authenticates.
const MAX_CLOCK_SKEW: Duration = Duration::from_secs(15 * 60);

/// How many characters a SigV4 signature is: the hex of a SHA-256 HMAC.
const SIGNATURE_CHARS: usize = 64;

/// The endpoint, Region and user a token has to have been generated for.
#[derive(Debug, Clone)]
pub struct TokenTarget<'a> {
    /// The host the instance's endpoint publishes.
    pub host: &'a str,
    /// The port it publishes.
    pub port: u16,
    /// The Region the instance lives in, which the token's credential scope must name.
    pub region: &'a str,
    /// The database user the session is logging in as.
    pub user: &'a str,
}

/// Why a token authenticates nobody.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenRefusal {
    /// It is not a presigned `connect` request at all.
    Malformed,
    /// It names another action than `connect`.
    NotAConnectToken,
    /// It was generated for another endpoint.
    AnotherEndpoint,
    /// It was generated for another database user.
    AnotherUser,
    /// Its credential scope names another signing service or another Region.
    AnotherScope,
    /// Its window has passed, has not opened, or is longer than AWS issues.
    OutsideItsWindow,
    /// It carries no SigV4 signature.
    Unsigned,
    /// Its signature is not the one the credential it names produces over the claims it
    /// carries, so the token was altered after it was signed.
    SignatureDoesNotMatch,
}

/// The ACCESS KEY ID the credential scope of `token` names: the key the presigned request was
/// signed with, which is the credential the token speaks for.
///
/// `<key>/<date>/<region>/<service>/aws4_request` — the key is the first segment, as SigV4
/// writes the scope. `None` for a value that is not a presigned request, or one carrying no
/// credential at all.
///
/// A READING OF THE TEXT, and nothing else: WHO that key speaks for is a question for the
/// services that hold credentials ([`super::proxy_client_auth`]), which is where a login
/// authenticated by a proxy's IAM setting takes it.
#[must_use]
pub fn signing_access_key_id(token: &str) -> Option<String> {
    let fields = query_fields(token)?;
    let credential = field_of(&fields, "X-Amz-Credential")?;
    let key = credential.split('/').next().unwrap_or_default();
    (!key.is_empty()).then(|| key.to_string())
}

/// The query fields of a presigned request, each as `(name, value)`.
fn query_fields(token: &str) -> Option<Vec<(String, String)>> {
    let (_authority, rest) = token.split_once('/')?;
    let query = rest.strip_prefix('?')?;
    Some(
        ::form_urlencoded::parse(query.as_bytes())
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
    )
}

/// The value of the field `name`, read however the request spelled its name.
fn field_of<'f>(fields: &'f [(String, String)], name: &str) -> Option<&'f str> {
    fields
        .iter()
        .find(|(held, _)| held.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

/// Whether `token` is an authentication token generated for `target`, as of `now`.
pub fn admits(token: &str, target: &TokenTarget<'_>, now: SystemTime) -> Result<(), TokenRefusal> {
    admits_at_one_of(
        token,
        &[(target.host, target.port)],
        target.region,
        target.user,
        now,
    )
}

/// [`admits`] for an endpoint that answers at SEVERAL addresses: whether `token` was generated
/// for `user` in `region` at ANY of `addresses`, as of `now`.
///
/// One endpoint, several pairs a client may legitimately have generated the token for. A DB
/// instance publishes its address and its port as two members, so a client composes exactly
/// one pair from them; `DBProxy$Endpoint` publishes ONE member carrying no port, so the client
/// completes it with the port of the databases the proxy's engine family names — and in this
/// emulator the published member carries the port of the listener as well, so the forms a
/// client can arrive with are several addresses OF ONE endpoint rather than several endpoints.
/// Which pairs those are is the caller's reading ([`super::wire_session`]); every other claim
/// the token carries is read here exactly once, for every address.
pub fn admits_at_one_of(
    token: &str,
    addresses: &[(&str, u16)],
    region: &str,
    user: &str,
    now: SystemTime,
) -> Result<(), TokenRefusal> {
    let (authority, _rest) = token.split_once('/').ok_or(TokenRefusal::Malformed)?;
    let (host, port) = authority.rsplit_once(':').ok_or(TokenRefusal::Malformed)?;
    let port: u16 = port.parse().map_err(|_| TokenRefusal::Malformed)?;
    let fields = query_fields(token).ok_or(TokenRefusal::Malformed)?;
    let field = |name: &str| field_of(&fields, name);

    if field("Action").ok_or(TokenRefusal::Malformed)? != TOKEN_ACTION {
        return Err(TokenRefusal::NotAConnectToken);
    }
    let names_the_endpoint = addresses
        .iter()
        .any(|(named, at)| host.eq_ignore_ascii_case(named) && port == *at);
    if !names_the_endpoint {
        return Err(TokenRefusal::AnotherEndpoint);
    }
    if field("DBUser").ok_or(TokenRefusal::Malformed)? != user {
        return Err(TokenRefusal::AnotherUser);
    }
    if field("X-Amz-Algorithm").ok_or(TokenRefusal::Malformed)? != SIGV4_ALGORITHM {
        return Err(TokenRefusal::AnotherScope);
    }
    // `<key>/<date>/<region>/<service>/aws4_request`: the Region and the service are what
    // say which endpoint the token was signed to reach.
    let credential = field("X-Amz-Credential").ok_or(TokenRefusal::Malformed)?;
    let scope: Vec<&str> = credential.split('/').collect();
    let scoped = scope.len() == 5
        && scope.get(2) == Some(&region)
        && scope.get(3) == Some(&TOKEN_SIGNING_SERVICE)
        && scope.get(4) == Some(&"aws4_request");
    if !scoped {
        return Err(TokenRefusal::AnotherScope);
    }
    let signature = field("X-Amz-Signature").ok_or(TokenRefusal::Unsigned)?;
    if signature.len() != SIGNATURE_CHARS
        || !signature.chars().all(|c| c.is_ascii_hexdigit())
    {
        return Err(TokenRefusal::Unsigned);
    }
    // ... and, where the credential the token names is one this emulator can resolve, the
    // signature over the claims above: it is the signature that BINDS them, so a token whose
    // user, endpoint or window was altered after signing is no credential for the login it now
    // claims.
    if signature_binds(token) == SignatureCheck::DoesNotMatch {
        return Err(TokenRefusal::SignatureDoesNotMatch);
    }
    within_window(
        field("X-Amz-Date").ok_or(TokenRefusal::Malformed)?,
        field("X-Amz-Expires").ok_or(TokenRefusal::Malformed)?,
        now,
    )
}

/// What recomputing a token's signature came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureCheck {
    /// The signature is the one the credential the token names produces over its own claims.
    Verified,
    /// It is not: the token was altered after it was signed, or signed with another key than
    /// its scope names.
    DoesNotMatch,
    /// It cannot be checked: the credential the token's scope names is not one this emulator
    /// holds the secret of, or the token is signed over headers this cannot reconstruct.
    Unverifiable,
}

/// Whether `token`'s signature is the one the credential its scope names produces over the
/// request the token itself states.
///
/// The credential is resolved against the key pair this emulator PUBLISHES
/// ([`::emulator_server::SigV4Authenticator::minted_credentials`]), which is the credential its
/// own callers sign with; every other key id belongs to a client whose secret this emulator
/// does not hold, which is [`SignatureCheck::Unverifiable`]. Nothing is written and no secret
/// leaves this function.
#[must_use]
pub fn signature_binds(token: &str) -> SignatureCheck {
    let Some((authority, _rest)) = token.split_once('/') else {
        return SignatureCheck::Unverifiable;
    };
    let Some(fields) = query_fields(token) else {
        return SignatureCheck::Unverifiable;
    };
    let field = |name: &str| field_of(&fields, name).map(str::to_string);
    let (Some(presented), Some(credential), Some(stamp), Some(expires), Some(signed_headers)) = (
        field("X-Amz-Signature"),
        field("X-Amz-Credential"),
        field("X-Amz-Date"),
        field("X-Amz-Expires"),
        field("X-Amz-SignedHeaders"),
    ) else {
        return SignatureCheck::Unverifiable;
    };
    // A token signed over more than the host header is one whose canonical request this cannot
    // rebuild: the values of those headers are the client's, and are not in the token.
    if !signed_headers.trim().eq_ignore_ascii_case(SIGNED_HEADERS) {
        return SignatureCheck::Unverifiable;
    }
    let scope: Vec<&str> = credential.split('/').collect();
    let (Some(key_id), Some(region)) = (scope.first(), scope.get(2)) else {
        return SignatureCheck::Unverifiable;
    };
    let Some(secret) = secret_of(key_id) else {
        return SignatureCheck::Unverifiable;
    };
    let (Some(signed_at), Ok(expires)) = (signing_instant(&stamp), expires.parse::<u64>()) else {
        return SignatureCheck::Unverifiable;
    };
    // The operation parameters of the request, which are the claims the signature covers
    // beside the endpoint and the window: everything the signer does not add back itself.
    let claimed: Vec<(String, String)> = fields
        .iter()
        .filter(|(name, _)| !name.to_ascii_uppercase().starts_with("X-AMZ-"))
        .cloned()
        .collect();
    let computed = signature_over(
        authority,
        &claimed,
        region,
        key_id,
        &secret,
        signed_at,
        expires,
    );
    match computed {
        Some(computed) if computed.eq_ignore_ascii_case(&presented) => SignatureCheck::Verified,
        Some(_) => SignatureCheck::DoesNotMatch,
        None => SignatureCheck::Unverifiable,
    }
}

/// The headers a token is signed over: `host` alone, which is what a presigned `connect`
/// request carries.
const SIGNED_HEADERS: &str = "host";

/// The SECRET of the access key `key_id`, where it is a credential this emulator published.
///
/// The one credential whose secret an endpoint of this process can resolve is the key pair the
/// emulator itself publishes and verifies its own callers' requests with; it is read here and
/// used for nothing but the signature below — never returned to a caller, logged or stored.
fn secret_of(key_id: &str) -> Option<String> {
    let published = ::emulator_server::SigV4Authenticator::minted_credentials()?;
    (published.access_key_id == key_id).then(|| published.secret_access_key.clone())
}

/// The SigV4 signature of the presigned `connect` request a token states, computed with the
/// signer this tree signs and verifies a presigned request with
/// ([`::service_common::in_process_sigv4::presigned_query_signature`]) so that nothing here
/// implements the signature a second time.
///
/// The request is the one the SDKs presign for a database authentication token: `GET` on the
/// endpoint's own authority with the token's operation parameters, signed for the `rds-db`
/// service in `region`, over the `host` header alone and with no body ("the token is a
/// presigned URL" generated by `generate_db_auth_token`).
fn signature_over(
    authority: &str,
    claimed: &[(String, String)],
    region: &str,
    key_id: &str,
    secret: &str,
    signed_at: SystemTime,
    expires: u64,
) -> Option<String> {
    let query: String = claimed
        .iter()
        .map(|(name, value)| {
            format!(
                "{}={}",
                ::form_urlencoded::byte_serialize(name.as_bytes()).collect::<String>(),
                ::form_urlencoded::byte_serialize(value.as_bytes()).collect::<String>()
            )
        })
        .collect::<Vec<String>>()
        .join("&");
    ::service_common::in_process_sigv4::presigned_query_signature(
        &::service_common::in_process_sigv4::PresignedRequest {
            method: "GET",
            url: &format!("https://{authority}/?{query}"),
            headers: &[(SIGNED_HEADERS, authority)],
            signing_name: TOKEN_SIGNING_SERVICE,
            region,
            signed_at,
            expires_in: Duration::from_secs(expires),
        },
        key_id,
        secret,
    )
}

/// Whether `now` lies in the window a token signed at `signed_at` and valid for `expires`
/// seconds is usable in.
fn within_window(signed_at: &str, expires: &str, now: SystemTime) -> Result<(), TokenRefusal> {
    let signed_at = signing_instant(signed_at).ok_or(TokenRefusal::Malformed)?;
    let lifetime = Duration::from_secs(
        expires
            .parse::<u64>()
            .map_err(|_| TokenRefusal::Malformed)?,
    );
    if lifetime.is_zero() || lifetime > MAX_TOKEN_LIFETIME {
        return Err(TokenRefusal::OutsideItsWindow);
    }
    if now > signed_at + lifetime || signed_at > now + MAX_CLOCK_SKEW {
        return Err(TokenRefusal::OutsideItsWindow);
    }
    Ok(())
}

/// The instant `X-Amz-Date` names, in the basic ISO 8601 form SigV4 writes it in
/// (`20260101T010203Z`), read through the calendar of the `chrono` crate rather than by
/// hand.
fn signing_instant(stamp: &str) -> Option<SystemTime> {
    let parsed = ::chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%dT%H%M%SZ").ok()?;
    let seconds = u64::try_from(parsed.and_utc().timestamp()).ok()?;
    Some(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The endpoint every token below is read against.
    fn target<'a>(user: &'a str) -> TokenTarget<'a> {
        TokenTarget {
            host: "127.0.0.1",
            port: 5432,
            region: "us-west-2",
            user,
        }
    }

    /// The claims one token carries, so a row states only the claim it varies.
    #[derive(Debug, Clone, Copy)]
    struct Claims<'a> {
        host: &'a str,
        port: u16,
        user: &'a str,
        action: &'a str,
        region: &'a str,
        service: &'a str,
        stamp: &'a str,
        expires: &'a str,
        signature: &'a str,
    }

    impl Claims<'_> {
        /// The token itself, built the way the SDKs build one.
        fn token(&self) -> String {
            let Self {
                host,
                port,
                user,
                action,
                region,
                service,
                stamp,
                expires,
                signature,
            } = self;
            format!(
                "{host}:{port}/?Action={action}&DBUser={user}\
                 &X-Amz-Algorithm={SIGV4_ALGORITHM}\
                 &X-Amz-Credential=AKIAEXAMPLE%2F20250101%2F{region}%2F{service}%2Faws4_request\
                 &X-Amz-Date={stamp}&X-Amz-Expires={expires}&X-Amz-SignedHeaders=host\
                 &X-Amz-Signature={signature}"
            )
        }
    }

    /// The token a client generated for this endpoint and this user, which every row below
    /// varies one claim of.
    fn generated() -> Claims<'static> {
        Claims {
            host: "127.0.0.1",
            port: 5432,
            user: "iamuser",
            action: "connect",
            region: "us-west-2",
            service: "rds-db",
            stamp: STAMP,
            expires: "900",
            signature: SIGNATURE,
        }
    }

    /// The signature shape a presigned request carries.
    const SIGNATURE: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    /// The instant the rows are signed at, in the form SigV4 writes it.
    const STAMP: &str = "20250115T020000Z";

    /// A token admits exactly the login it was generated for: the rows differ along every
    /// claim the token carries — the endpoint, the user, the action, the scope, the window
    /// and the signature.
    #[test]
    fn a_token_admits_the_one_login_it_was_generated_for() {
        let signed = signing_instant(STAMP).expect("the stamp is a signing instant");
        let now = signed + Duration::from_secs(1);
        let rows: Vec<(&str, String, Result<(), TokenRefusal>)> = vec![
            ("the token the client generated", generated().token(), Ok(())),
            (
                "a token for another host",
                Claims {
                    host: "other.host",
                    ..generated()
                }
                .token(),
                Err(TokenRefusal::AnotherEndpoint),
            ),
            (
                "a token for another port",
                Claims {
                    port: 15_432,
                    ..generated()
                }
                .token(),
                Err(TokenRefusal::AnotherEndpoint),
            ),
            (
                "a token for another user",
                Claims {
                    user: "someone",
                    ..generated()
                }
                .token(),
                Err(TokenRefusal::AnotherUser),
            ),
            (
                "a token for another action",
                Claims {
                    action: "describe",
                    ..generated()
                }
                .token(),
                Err(TokenRefusal::NotAConnectToken),
            ),
            (
                "a token signed for another Region",
                Claims {
                    region: "eu-west-1",
                    ..generated()
                }
                .token(),
                Err(TokenRefusal::AnotherScope),
            ),
            (
                "a token signed for another service",
                Claims {
                    service: "rds",
                    ..generated()
                }
                .token(),
                Err(TokenRefusal::AnotherScope),
            ),
            (
                "a token whose window has passed",
                Claims {
                    stamp: "20250115T010000Z",
                    ..generated()
                }
                .token(),
                Err(TokenRefusal::OutsideItsWindow),
            ),
            (
                "a token claiming a longer lifetime than AWS issues",
                Claims {
                    expires: "901",
                    ..generated()
                }
                .token(),
                Err(TokenRefusal::OutsideItsWindow),
            ),
            (
                "a token signed far in the future",
                Claims {
                    stamp: "20250115T050000Z",
                    ..generated()
                }
                .token(),
                Err(TokenRefusal::OutsideItsWindow),
            ),
            (
                "a token carrying no signature",
                Claims {
                    signature: "not-a-signature",
                    ..generated()
                }
                .token(),
                Err(TokenRefusal::Unsigned),
            ),
            (
                "a password that is not a token at all",
                "a-password".to_string(),
                Err(TokenRefusal::Malformed),
            ),
        ];
        for (case, token, expected) in rows {
            let found = admits(&token, &target("iamuser"), now);
            assert_eq!(
                found, expected,
                "case {case:?}: expected {expected:?}, got {found:?} for {token}"
            );
        }
        // And the same token is still read against the clock: once its lifetime has
        // elapsed it admits nobody.
        let late = signed + Duration::from_secs(901);
        assert_eq!(
            admits(&generated().token(), &target("iamuser"), late),
            Err(TokenRefusal::OutsideItsWindow),
            "case the token after its lifetime: expected it to be outside its window"
        );
    }

    /// RULE: the signature a token carries is computed over every claim it states — the
    /// endpoint, the DB user, the Region, the signing instant and the window — with the secret
    /// of the credential its scope names, so changing any one of them (or the key) is a
    /// different signature.
    ///
    /// This is what makes a token BINDING: the rows differ along each signed claim in turn, and
    /// each one has to answer a different signature than the token the client was given.
    #[test]
    fn the_signature_covers_every_claim_the_token_states() {
        let signed_at = signing_instant(STAMP).expect("the stamp is a signing instant");
        let claims = |user: &str| {
            vec![
                ("Action".to_string(), TOKEN_ACTION.to_string()),
                ("DBUser".to_string(), user.to_string()),
            ]
        };
        let signature = |authority: &str,
                         user: &str,
                         region: &str,
                         key: &str,
                         secret: &str,
                         at: SystemTime,
                         expires: u64| {
            signature_over(
                authority,
                &claims(user),
                region,
                key,
                secret,
                at,
                expires,
            )
            .expect("the request is signable")
        };
        let given = signature(
            "127.0.0.1:5432",
            "iamuser",
            "us-west-2",
            "AKIAEXAMPLE",
            "a-secret",
            signed_at,
            900,
        );
        // The same request signed again is the same signature: the signature is a function of
        // the claims and the key, and of nothing else.
        assert_eq!(
            given,
            signature(
                "127.0.0.1:5432",
                "iamuser",
                "us-west-2",
                "AKIAEXAMPLE",
                "a-secret",
                signed_at,
                900
            ),
            "the same claims under the same key must answer the same signature"
        );
        let rows: Vec<(&str, String)> = vec![
            (
                "another DB user",
                signature(
                    "127.0.0.1:5432",
                    "someone",
                    "us-west-2",
                    "AKIAEXAMPLE",
                    "a-secret",
                    signed_at,
                    900,
                ),
            ),
            (
                "another endpoint",
                signature(
                    "other.host:5432",
                    "iamuser",
                    "us-west-2",
                    "AKIAEXAMPLE",
                    "a-secret",
                    signed_at,
                    900,
                ),
            ),
            (
                "another port",
                signature(
                    "127.0.0.1:15432",
                    "iamuser",
                    "us-west-2",
                    "AKIAEXAMPLE",
                    "a-secret",
                    signed_at,
                    900,
                ),
            ),
            (
                "another Region",
                signature(
                    "127.0.0.1:5432",
                    "iamuser",
                    "eu-west-1",
                    "AKIAEXAMPLE",
                    "a-secret",
                    signed_at,
                    900,
                ),
            ),
            (
                "another signing instant",
                signature(
                    "127.0.0.1:5432",
                    "iamuser",
                    "us-west-2",
                    "AKIAEXAMPLE",
                    "a-secret",
                    signed_at + Duration::from_secs(1),
                    900,
                ),
            ),
            (
                "another window",
                signature(
                    "127.0.0.1:5432",
                    "iamuser",
                    "us-west-2",
                    "AKIAEXAMPLE",
                    "a-secret",
                    signed_at,
                    600,
                ),
            ),
            (
                "another access key",
                signature(
                    "127.0.0.1:5432",
                    "iamuser",
                    "us-west-2",
                    "AKIAOTHEREXAMPLE",
                    "a-secret",
                    signed_at,
                    900,
                ),
            ),
            (
                "another secret",
                signature(
                    "127.0.0.1:5432",
                    "iamuser",
                    "us-west-2",
                    "AKIAEXAMPLE",
                    "another-secret",
                    signed_at,
                    900,
                ),
            ),
        ];
        for (case, altered) in rows {
            assert_ne!(
                altered, given,
                "case {case:?}: expected a signature of its own, got the one the client was \
                 given"
            );
        }
    }

    /// RULE: a token whose signature IS the one the credential its scope names produces over
    /// its claims authenticates the login it was generated for; one whose claims were altered
    /// after it was signed authenticates nobody, whichever claim was altered.
    ///
    /// The rows span what the rule generalises over: the token as it was signed, and the same
    /// token with each signed claim changed in turn — the DB user (the forged login this
    /// closes), the endpoint, the window and the signature itself.
    #[test]
    fn a_token_whose_claims_were_altered_after_signing_authenticates_nobody() {
        // The credential this process publishes is the one credential whose secret an endpoint
        // of it can resolve, so it is the credential a verifiable token is signed with.
        let published = ::emulator_server::SigV4Authenticator::for_this_process();
        let now = ::std::time::SystemTime::now();
        let signed = signed_token(&published.access_key_id, &published.secret_access_key, now);

        // (case, the token, whether its signature is the one its claims were signed with)
        let rows: Vec<(&str, String, SignatureCheck)> = vec![
            ("the token the client signed", signed.clone(), SignatureCheck::Verified),
            (
                "the same token with another DB user written into it",
                signed.replace("DBUser=iamuser", "DBUser=someone"),
                SignatureCheck::DoesNotMatch,
            ),
            (
                "the same token with another host written into it",
                signed.replace("127.0.0.1:5432/", "other.host:5432/"),
                SignatureCheck::DoesNotMatch,
            ),
            (
                "the same token with another port written into it",
                signed.replace("127.0.0.1:5432/", "127.0.0.1:15432/"),
                SignatureCheck::DoesNotMatch,
            ),
            (
                "the same token with a longer window written into it",
                signed.replace("X-Amz-Expires=900", "X-Amz-Expires=600"),
                SignatureCheck::DoesNotMatch,
            ),
            (
                "the same token with its signature altered",
                flipped_signature(&signed),
                SignatureCheck::DoesNotMatch,
            ),
        ];
        for (case, token, expected) in rows {
            let found = signature_binds(&token);
            assert_eq!(
                found, expected,
                "case {case:?}: expected {expected:?}, got {found:?}"
            );
        }

        // ... and that is what the LOGIN decision does with it: the token as signed admits the
        // user it names, and the forged one — whose every claim now holds for the login it is
        // presented for — is refused for its signature.
        assert_eq!(
            admits(&signed, &target("iamuser"), now),
            Ok(()),
            "the token the client signed must admit the login it was generated for"
        );
        let forged = signed.replace("DBUser=iamuser", "DBUser=someone");
        assert_eq!(
            admits(&forged, &target("someone"), now),
            Err(TokenRefusal::SignatureDoesNotMatch),
            "a token minted for another DB user and rewritten for this one must be refused"
        );
    }

    /// The token a client generated for [`target`]'s endpoint and the user `iamuser` at `now`,
    /// signed with the credential `key_id`/`secret` — the shape `generate_db_auth_token`
    /// produces, with the signature that credential really puts on it.
    fn signed_token(key_id: &str, secret: &str, now: SystemTime) -> String {
        let target = target("iamuser");
        let authority = format!("{}:{}", target.host, target.port);
        let claimed = vec![
            ("Action".to_string(), TOKEN_ACTION.to_string()),
            ("DBUser".to_string(), target.user.to_string()),
        ];
        let seconds = i64::try_from(
            now.duration_since(SystemTime::UNIX_EPOCH)
                .expect("the signing instant is after the epoch")
                .as_secs(),
        )
        .expect("the signing instant fits");
        let stamp = ::chrono::DateTime::from_timestamp(seconds, 0)
            .expect("the signing instant is a calendar instant")
            .format("%Y%m%dT%H%M%SZ")
            .to_string();
        let signed_at = signing_instant(&stamp).expect("the stamp is a signing instant");
        let expires: u64 = 900;
        let signature = signature_over(
            &authority,
            &claimed,
            target.region,
            key_id,
            secret,
            signed_at,
            expires,
        )
        .expect("the request is signable");
        let date = &stamp[..8];
        format!(
            "{authority}/?Action={TOKEN_ACTION}&DBUser={user}\
             &X-Amz-Algorithm={SIGV4_ALGORITHM}\
             &X-Amz-Credential={key_id}%2F{date}%2F{region}%2F{TOKEN_SIGNING_SERVICE}\
             %2Faws4_request\
             &X-Amz-Date={stamp}&X-Amz-Expires={expires}&X-Amz-SignedHeaders={SIGNED_HEADERS}\
             &X-Amz-Signature={signature}",
            user = target.user,
            region = target.region,
        )
    }

    /// The same token with ONE character of its signature changed, which is the least a client
    /// can alter: still a signature's own shape, and not the signature of anything.
    fn flipped_signature(token: &str) -> String {
        let (before, signature) = token
            .split_once("X-Amz-Signature=")
            .expect("the token carries a signature");
        let flipped: String = signature
            .chars()
            .enumerate()
            .map(|(at, character)| match (at, character) {
                (0, '0') => '1',
                (0, _) => '0',
                (_, character) => character,
            })
            .collect();
        format!("{before}X-Amz-Signature={flipped}")
    }

    /// RULE: a token signed with a credential this emulator holds no secret for cannot be
    /// checked at all, which is what every token a client minted with its own key is — so the
    /// reading answers that it is unverifiable rather than refusing it.
    #[test]
    fn a_token_signed_with_a_credential_this_emulator_does_not_hold_is_unverifiable() {
        let rows: Vec<(&str, String)> = vec![
            ("the token a client generated", generated().token()),
            (
                "a token carrying no credential scope",
                "127.0.0.1:5432/?Action=connect&DBUser=iamuser".to_string(),
            ),
            ("a password that is no token at all", "a-password".to_string()),
        ];
        for (case, token) in rows {
            let found = signature_binds(&token);
            assert_eq!(
                found,
                SignatureCheck::Unverifiable,
                "case {case:?}: expected it to be unverifiable, got {found:?}"
            );
        }
    }

    /// RULE: the credential a token was signed with is the FIRST segment of its credential
    /// scope, which is the key the principal behind the token is resolved by; a value carrying
    /// no such scope names no credential at all.
    ///
    /// The rows differ along what the token carries: a scope naming a long-term key, one
    /// naming a session key, a presigned request carrying no credential field, and a password
    /// that is no token.
    #[test]
    fn the_key_a_token_was_signed_with_is_the_first_segment_of_its_scope() {
        let rows: Vec<(&str, String, Option<String>)> = vec![
            (
                "the token the client generated",
                generated().token(),
                Some("AKIAEXAMPLE".to_string()),
            ),
            (
                "a scope naming a session key",
                generated().token().replace("AKIAEXAMPLE", "ASIASESSIONKEY"),
                Some("ASIASESSIONKEY".to_string()),
            ),
            (
                "a presigned request carrying no credential",
                "127.0.0.1:5432/?Action=connect&DBUser=iamuser".to_string(),
                None,
            ),
            (
                "a password that is not a token at all",
                "a-password".to_string(),
                None,
            ),
        ];
        for (case, token, expected) in rows {
            let found = signing_access_key_id(&token);
            assert_eq!(
                found, expected,
                "case {case:?}: expected {expected:?}, got {found:?}"
            );
        }
    }
}
