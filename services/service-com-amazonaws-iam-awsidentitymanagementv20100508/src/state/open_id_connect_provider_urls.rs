// SPDX-License-Identifier: CC0-1.0

//! The URL an OIDC provider of this account is REGISTERED under, and the one a read of it
//! REPORTS.
//!
//! A provider's URL is a value its registration CARRIED: "the URL of the identity provider.
//! The URL must begin with https:// and should correspond to the iss claim in the provider's
//! OpenID Connect ID tokens. Per the OIDC standard, path components are allowed but query
//! parameters are not" (`CreateOpenIDConnectProvider$Url`). IAM stores it with the scheme
//! removed — the host-and-path form the provider's ARN is built from
//! ([`super::open_id_connect_provider_arn`]) and the form a relying party compares a token's
//! `iss` claim against — and a read of the provider reports that host-and-path form
//! (`GetOpenIDConnectProvider$Url`).
//!
//! That reported URL is an address a relying party FETCHES: the provider's metadata is read
//! at `<Url>/.well-known/openid-configuration` and then its key set, so the authority it
//! announces has to be one the metadata is actually served at. For a provider whose issuer
//! is hosted by AWS itself — a Cognito user pool, an EKS cluster's OIDC provider — the
//! service that hosts it is EMULATED here, and it publishes that issuer on the address this
//! emulator is reached at with the path AWS gives the issuer kept as it is (the user pool's
//! id, the cluster's `/id/<oidc id>`). So a registered issuer under one of AWS's own endpoint
//! zones is reported on this emulator's own authority ([`announced_open_id_connect_url`]),
//! which is where that issuer's documents resolve; its path, and the scheme-stripped form,
//! are untouched, so the value still names the same provider.
//!
//! A provider registered at any OTHER host names an identity provider OUTSIDE the emulated
//! partition — a third-party IdP this emulator does not stand in for, and no more reachable
//! from AWS than from here — and is reported exactly as registered.
//!
//! Split out of [`super`] so the readings of a provider's URL live beside the record it is
//! stored in.

#[allow(unused_imports)]
use super::*;

/// The host-and-path form of the registered URL `url` — what the account STORES for a
/// provider and what its ARN is derived from — or `None` for a value outside the published
/// form of `CreateOpenIDConnectProvider$Url`.
///
/// Three readings, each the doc sentence's own: the value has to begin with the scheme the
/// URL "must begin with" ([`OPEN_ID_CONNECT_URL_SCHEME`]), it may not carry the query the
/// standard does not allow, and it has to name a host, since a URL "typically consists of
/// only a hostname" and one whose first path segment is empty identifies no provider.
///
/// The ONE place a registered URL is read into its stored form, so the text the ARN is
/// derived from, the text a second create collides with and the text a read is built from
/// cannot diverge.
#[must_use]
pub fn registered_open_id_connect_url(url: &str) -> Option<&str> {
    let host_and_path = url.strip_prefix(OPEN_ID_CONNECT_URL_SCHEME)?;
    if host_and_path.contains('?') {
        return None;
    }
    let host = host_and_path.split('/').next().unwrap_or_default();
    (!host.is_empty()).then_some(host_and_path)
}

/// The host-and-path a read REPORTS for a provider registered under the stored
/// `host_and_path` on an emulator reached at `announced_authority`.
///
/// The authority is this emulator's own whenever the registered issuer is hosted under one of
/// AWS's own endpoint zones
/// ([`::service_common::data_plane_addressing::addresses_an_aws_endpoint`]), because such an
/// issuer belongs to a service this emulator EMULATES and that service publishes it on the
/// address this emulator is reached at — so the announced authority is the one the provider's
/// discovery document and key set are served on. Everything after the authority is kept
/// character for character, which is what keeps the value naming the same provider: the path
/// is the issuer's own identifier (a user pool's id, a cluster's `/id/<oidc id>`).
///
/// Every other registered issuer is reported as registered: its host names an identity
/// provider outside the emulated partition, which nothing here serves and nothing here
/// stands in for.
#[must_use]
pub fn announced_open_id_connect_url(host_and_path: &str, announced_authority: &str) -> String {
    let (authority, path) = match host_and_path.split_once('/') {
        Some((authority, path)) => (authority, Some(path)),
        None => (host_and_path, None),
    };
    if announced_authority.is_empty()
        || !::service_common::data_plane_addressing::addresses_an_aws_endpoint(authority)
    {
        return host_and_path.to_string();
    }
    match path {
        Some(path) => format!("{announced_authority}/{path}"),
        None => announced_authority.to_string(),
    }
}

impl OpenIdConnectProviderRecord {
    /// "The URL that the IAM OIDC provider resource object is associated with"
    /// (`GetOpenIDConnectProvider$Url`), as a read of this provider reports it: the
    /// registered host-and-path, announced on the address this emulator is reached at
    /// whenever the registered issuer is one of AWS's own hosts
    /// ([`announced_open_id_connect_url`]).
    ///
    /// A READ: the value is built from what the create stored and nothing else, so two reads
    /// of one provider report one URL.
    #[must_use]
    pub fn reported_url(&self) -> String {
        match self.announced_authority.as_deref() {
            Some(announced) => announced_open_id_connect_url(&self.url, announced),
            None => self.url.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a registered URL inside the published form is stored as its host-and-path, with
    /// the scheme removed and every other character kept; one outside that form is read as
    /// naming no provider.
    #[test]
    fn a_registered_url_is_stored_as_its_host_and_path() {
        // The rows differ along what the rule generalises over: whether the scheme is the
        // one the URL must begin with, how many path segments the issuer carries, whether it
        // carries a path at all, whether it names a host, and whether it carries a query.
        let rows: [(&str, &str, Option<&str>); 9] = [
            (
                "a host alone",
                "https://server.example.org",
                Some("server.example.org"),
            ),
            (
                "a host and one path segment",
                "https://server.example.org/oidc",
                Some("server.example.org/oidc"),
            ),
            (
                "a host and several path segments",
                "https://oidc.eks.eu-west-1.amazonaws.com/id/7A1B2C3D/extra",
                Some("oidc.eks.eu-west-1.amazonaws.com/id/7A1B2C3D/extra"),
            ),
            (
                "an issuer of a service AWS itself hosts, which is stored as registered",
                "https://cognito-idp.us-west-2.amazonaws.com/us-west-2_A1b2C3d4E",
                Some("cognito-idp.us-west-2.amazonaws.com/us-west-2_A1b2C3d4E"),
            ),
            (
                "a host with a port, kept as written",
                "https://server.example.org:8443/oidc",
                Some("server.example.org:8443/oidc"),
            ),
            ("the other scheme", "http://server.example.org", None),
            ("no scheme at all", "server.example.org", None),
            (
                "a query, which the standard does not allow",
                "https://server.example.org/oidc?audience=a",
                None,
            ),
            ("no host at all", "https:///oidc", None),
        ];

        for (case, registered, expected) in rows {
            let stored = registered_open_id_connect_url(registered);
            assert_eq!(
                stored, expected,
                "case {case:?}: expected {expected:?}, got {stored:?}"
            );
        }
    }

    /// RULE: a provider whose registered issuer is hosted under one of AWS's own endpoint
    /// zones is reported on the authority this emulator is reached at, with the registered
    /// path kept; a provider registered at any other host is reported as registered.
    #[test]
    fn an_issuer_aws_hosts_is_reported_on_the_address_this_emulator_answers_on() {
        // The rows differ along what the rule generalises over: which AWS endpoint zone the
        // issuer sits in, how many path segments it carries, whether it carries a path at
        // all, whether the host is one of AWS's own, and what address this emulator is
        // reached at. The zones are the shared list
        // (`service_common::data_plane_addressing::AWS_ENDPOINT_DNS_SUFFIXES`), which
        // carries `api.aws` beside `amazonaws.com` — the row below is one the issue cited
        // none of.
        let rows: [(&str, &str, &str, &str); 9] = [
            (
                "a user pool's issuer, whose path is the pool id",
                "cognito-idp.eu-central-1.amazonaws.com/eu-central-1_A1b2C3d4E",
                "127.0.0.1:9297",
                "127.0.0.1:9297/eu-central-1_A1b2C3d4E",
            ),
            (
                "a cluster's issuer, whose path carries two segments",
                "oidc.eks.eu-west-1.amazonaws.com/id/2B6EB643B85E6AAD92C38B3A3EF35FAE",
                "localhost:9297",
                "localhost:9297/id/2B6EB643B85E6AAD92C38B3A3EF35FAE",
            ),
            (
                "an AWS host with no path at all",
                "cognito-idp.us-west-2.amazonaws.com",
                "localhost:9297",
                "localhost:9297",
            ),
            (
                "an AWS host in the dual-stack zone",
                "oidc.eks.us-east-1.api.aws/id/ABCDEF",
                "emulator.internal:8443",
                "emulator.internal:8443/id/ABCDEF",
            ),
            (
                "an AWS host in the China partition's zone",
                "cognito-idp.cn-north-1.amazonaws.com.cn/cn-north-1_Pool",
                "127.0.0.1:9297",
                "127.0.0.1:9297/cn-north-1_Pool",
            ),
            (
                "a third-party identity provider, which nothing here hosts",
                "token.actions.githubusercontent.com",
                "127.0.0.1:9297",
                "token.actions.githubusercontent.com",
            ),
            (
                "a third-party issuer with a path",
                "server.example.org/oidc",
                "127.0.0.1:9297",
                "server.example.org/oidc",
            ),
            (
                "an issuer already announced on this emulator's own address",
                "127.0.0.1:9297/us-west-2_A1b2C3d4E",
                "127.0.0.1:9297",
                "127.0.0.1:9297/us-west-2_A1b2C3d4E",
            ),
            (
                "an emulator with no address of its own to announce",
                "cognito-idp.us-west-2.amazonaws.com/us-west-2_A1b2C3d4E",
                "",
                "cognito-idp.us-west-2.amazonaws.com/us-west-2_A1b2C3d4E",
            ),
        ];

        for (case, registered, announced, expected) in rows {
            let reported = announced_open_id_connect_url(registered, announced);
            assert_eq!(
                reported, expected,
                "case {case:?}: expected {expected:?}, got {reported:?}"
            );
        }
    }

    /// RULE, as the record reports it: a provider registered with no address of this
    /// emulator to announce reports its registered URL, and one registered through an
    /// endpoint of this emulator reports that endpoint's authority.
    #[test]
    fn a_provider_reports_the_url_built_from_what_its_create_stored() {
        let record = |announced: Option<&str>| OpenIdConnectProviderRecord {
            url: "cognito-idp.us-west-2.amazonaws.com/us-west-2_A1b2C3d4E".to_string(),
            client_id_list: Vec::new(),
            thumbprint_list: Vec::new(),
            create_date: ::aws_smithy_types::DateTime::from_secs(0),
            tags: None,
            context_provider: None,
            identity_center_instance_arn: None,
            announced_authority: announced.map(str::to_string),
        };
        for (case, announced, expected) in [
            (
                "a provider registered through an endpoint of this emulator",
                Some("127.0.0.1:9297"),
                "127.0.0.1:9297/us-west-2_A1b2C3d4E",
            ),
            (
                "a provider registered with no endpoint to announce",
                None,
                "cognito-idp.us-west-2.amazonaws.com/us-west-2_A1b2C3d4E",
            ),
        ] {
            let reported = record(announced).reported_url();
            assert_eq!(
                reported, expected,
                "case {case:?}: expected {expected:?}, got {reported:?}"
            );
        }
    }
}
