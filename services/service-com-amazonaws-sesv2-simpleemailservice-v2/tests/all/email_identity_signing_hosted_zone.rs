// SPDX-License-Identifier: CC0-1.0

//! What `GetEmailIdentity` reports as an identity's DKIM publishing zone, end to end over
//! HTTP.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with this service
//! registered — so routing, label decoding, the handler and serialization are all exercised.
//!
//! The rule these cases pin: `DkimAttributes$SigningHostedZone` is "the hosted zone where
//! Amazon SES publishes the DKIM public key TXT records for this email identity", and SES
//! publishes those keys only for a setup whose key pair it GENERATED and whose token set it
//! drew — Easy DKIM — so a read reports the zone for exactly those identities and reports no
//! zone at all for every other one. For an identity that has it, the zone is the one the CNAME
//! of each token of the setup points at, which is what makes
//! `<token>._domainkey.<identity>` -> `<token>.<SigningHostedZone>` the record pair the
//! identity's owner publishes and the one SES then looks for; so the zone a read reports is a
//! property of the whole setup rather than of one token, and every token of one identity is
//! published in the same zone.
//!
//! The rows span what the rule generalises over: how DKIM was configured for the identity
//! (Easy DKIM at the length a create asks for and at each length the model publishes, Bring
//! Your Own DKIM, and no DKIM at all), the identity kind (a domain and an address), and the
//! domain spellings a declaration can state (a second-level name, a subdomain, mixed case).

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_sesv2_simpleemailservice_v2::state::DKIM_PUBLICATION_HOST;
use service_com_amazonaws_sesv2_simpleemailservice_v2::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// One answered request: the status and the parsed body.
struct Reply {
    status: u16,
    body: Value,
}

impl Reply {
    /// The `DkimAttributes` object the read reported, or `Value::Null` when absent.
    fn dkim(&self) -> Value {
        self.body
            .get("DkimAttributes")
            .cloned()
            .unwrap_or(Value::Null)
    }

    /// `DkimAttributes$SigningHostedZone`, or `None` where the read reports none.
    fn signing_hosted_zone(&self) -> Option<String> {
        self.dkim()
            .get("SigningHostedZone")
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// `DkimAttributes$Tokens`, which is the empty list where the read reports none.
    fn tokens(&self) -> Vec<String> {
        self.dkim()
            .get("Tokens")
            .and_then(Value::as_array)
            .map(|tokens| {
                tokens
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// `DkimAttributes$SigningAttributesOrigin`, or an empty string where absent.
    fn origin(&self) -> String {
        self.dkim()
            .get("SigningAttributesOrigin")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// The emulated service behind its router.
struct Ses {
    router: MultiServiceRouter,
}

impl Ses {
    fn new() -> Self {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // These cases exercise handler behaviour, not SigV4.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> Reply {
        let payload = match &body {
            Some(value) => bytes::Bytes::from(serde_json::to_vec(value).expect("serialize body")),
            None => bytes::Bytes::new(),
        };
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://email.us-east-1.amazonaws.com{path}"))
            .header("host", "email.us-east-1.amazonaws.com")
            .header("content-type", "application/json")
            .header(
                "authorization",
                "AWS4-HMAC-SHA256 Credential=AKIAEMULATOR0000000/20260101/us-east-1/ses/aws4_request, SignedHeaders=host, Signature=00",
            )
            .body(payload)
            .expect("build request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Reply { status, body }
    }

    async fn create(&self, body: Value) -> Reply {
        self.call("POST", "/v2/email/identities", Some(body)).await
    }

    async fn get(&self, identity: &str) -> Reply {
        self.call("GET", &format!("/v2/email/identities/{identity}"), None)
            .await
    }
}

/// One identity the rule has to hold for.
struct Case {
    case: &'static str,
    /// The name the identity is created and read under.
    identity: &'static str,
    /// The `CreateEmailIdentity` body that fixes its DKIM configuration.
    create: fn(&'static str) -> Value,
    /// Whether SES GENERATED this identity's key pair and drew its token set, which is the
    /// one condition under which it publishes the keys itself.
    ses_publishes_the_keys: bool,
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "a domain identity with Easy DKIM at the length a create asks for",
            identity: "notices.example.com",
            create: |identity| json!({ "EmailIdentity": identity }),
            ses_publishes_the_keys: true,
        },
        Case {
            case: "a domain identity with Easy DKIM at the shorter published key length",
            identity: "short.example.org",
            create: |identity| {
                json!({
                    "EmailIdentity": identity,
                    "DkimSigningAttributes": { "NextSigningKeyLength": "RSA_1024_BIT" },
                })
            },
            ses_publishes_the_keys: true,
        },
        Case {
            case: "a domain identity with Easy DKIM at the longer published key length",
            identity: "mail.long.example.org",
            create: |identity| {
                json!({
                    "EmailIdentity": identity,
                    "DkimSigningAttributes": { "NextSigningKeyLength": "RSA_2048_BIT" },
                })
            },
            ses_publishes_the_keys: true,
        },
        Case {
            case: "a domain identity whose name is spelled in mixed case",
            identity: "Mixed.Case.Example.NET",
            create: |identity| json!({ "EmailIdentity": identity }),
            ses_publishes_the_keys: true,
        },
        Case {
            // Bring Your Own DKIM: the caller owns the pair, so SES generated no key and
            // publishes none — the selector names a record the caller publishes themselves.
            case: "a domain identity whose key pair the caller owns",
            identity: "byo.example.net",
            create: |identity| {
                json!({
                    "EmailIdentity": identity,
                    "DkimSigningAttributes": {
                        "DomainSigningSelector": "selector7",
                        "DomainSigningPrivateKey": "dGhpcyBpcyBub3QgYSByZWFsIGtleQ==",
                    },
                })
            },
            ses_publishes_the_keys: false,
        },
        Case {
            // DKIM signing applies to domains, so nothing at all is configured for an
            // address identity and there is no zone to report.
            case: "an email address identity, which has no DKIM setup",
            identity: "solo@uncovered.example.com",
            create: |identity| json!({ "EmailIdentity": identity }),
            ses_publishes_the_keys: false,
        },
        Case {
            case: "an email address identity spelled in mixed case",
            identity: "No-Reply@Mixed.Example.COM",
            create: |identity| json!({ "EmailIdentity": identity }),
            ses_publishes_the_keys: false,
        },
    ]
}

#[tokio::test]
async fn a_read_reports_the_publishing_zone_for_exactly_the_setups_ses_publishes() {
    for case in cases() {
        let label = case.case;
        let ses = Ses::new();
        let created = ses.create((case.create)(case.identity)).await;
        assert_eq!(
            created.status, 200,
            "case {label:?}: expected the identity to be created, got {} with {}",
            created.status, created.body
        );

        let read = ses.get(case.identity).await;
        assert_eq!(
            read.status, 200,
            "case {label:?}: expected the identity to be readable, got {} with {}",
            read.status, read.body
        );

        let zone = read.signing_hosted_zone();
        if !case.ses_publishes_the_keys {
            assert_eq!(
                zone, None,
                "case {label:?}: expected no publishing zone for a setup SES did not generate, \
                 got {zone:?} in {}",
                read.body
            );
            continue;
        }

        // SES generated the pair and drew the token set, so it publishes the keys: the zone is
        // reported, and it is the zone the publication search looks those records up in — the
        // CNAME target the setup instructions tell the owner to point each token at.
        let zone = zone.unwrap_or_else(|| {
            panic!(
                "case {label:?}: expected a publishing zone for an Easy DKIM setup, got {}",
                read.body
            )
        });
        assert_eq!(
            zone, DKIM_PUBLICATION_HOST,
            "case {label:?}: expected the zone the published records point at, got {zone:?}"
        );
        assert_eq!(
            read.origin(),
            "AWS_SES",
            "case {label:?}: expected the Easy DKIM origin beside the zone, got {}",
            read.body
        );

        // Every token of one setup is published in that SAME zone, which is what makes the zone
        // a property of the setup rather than of one token: the records the owner publishes are
        // `<token>._domainkey.<identity>` -> `<token>.<zone>`, one per token.
        let tokens = read.tokens();
        assert!(
            !tokens.is_empty(),
            "case {label:?}: expected a token set beside the zone, got {}",
            read.body
        );
        for token in &tokens {
            assert!(
                !zone.contains(token.as_str()),
                "case {label:?}: expected the zone to carry no token of its own setup, got \
                 {zone:?} against {token:?}"
            );
        }

        // ...and the zone does not change when the setup is read again, so a client that
        // published what one read told it keeps reading the same records back.
        let again = ses.get(case.identity).await;
        assert_eq!(
            again.signing_hosted_zone().as_deref(),
            Some(zone.as_str()),
            "case {label:?}: expected the same publishing zone on a second read, got {}",
            again.body
        );
        assert_eq!(
            again.tokens(),
            tokens,
            "case {label:?}: expected the same token set on a second read, got {}",
            again.body
        );
    }
}
