// SPDX-License-Identifier: CC0-1.0

//! Authorization on EVERY data-plane URL the control plane publishes — not only the one
//! HLS manifest and the one ingest endpoint a recorded run happens to use.
//!
//! The rule: a request addressed to a hostname this service publishes is answered by this
//! service with an AUTHORIZATION decision, never by a routing failure — an ingest push
//! carrying no SigV4 credential is `403` with an access-denied body (MediaPackage v2 vends
//! no ingest credential), and an egress fetch is `403` until the addressed origin
//! endpoint's resource policy allows the action the request's method needs to the `*`
//! principal, falling through to the object lookup (`404`, since nothing is packaged) only
//! once it does.
//!
//! `rejection_rule_and_negative_paths.rs` (rule 6) pins that rule in its ONE-row form: the
//! HLS manifest of a TS endpoint, the first ingest endpoint, and the shapes of resource
//! policy that do and do not grant. This suite is the same rule along the axes that row
//! fixes — the manifest FAMILY an endpoint publishes a URL for (and so its container type
//! and URL suffix), the OBJECT under the endpoint's path (the published manifest and a
//! segment beside it), the request METHOD with the action it needs, the channel's input
//! type, and the INDEX of the ingest endpoint within a channel's redundant pair. It does
//! not vary the resource names, which the rule does not generalise over, and it leaves the
//! credential axis to `data_plane_credentials.rs`, which runs with signature verification
//! on.
//!
//! The client, the policy writer and the URL splitter are the ones
//! `rejection_rule_and_negative_paths` already owns, reached through `pub(crate)`, so there
//! is no second copy of them here.
//!
//! The second rule here is about the push that DOES carry a credential. A contribution
//! encoder streams its segments, so the payload hash its SigV4 signature covers is the one
//! the request declares in `x-amz-content-sha256` rather than one the ingest front end
//! computes for it: a push that declares none, or declares a digest that is not the digest
//! of the body that arrived, carries a signature that cannot be held to the request as
//! presented and is refused `403` in the SIGNATURE class — a different answer from the
//! access-denied `403` a push presenting no credential gets. Its rows differ along the
//! declaration (absent, each marker SigV4 defines, the body's own digest, a digest of other
//! bytes, a value that is neither) crossed with the write methods, and the egress half is
//! swept too, since a fetch carries no payload to declare a hash of and so is gated by the
//! resource policy alone.
//!
//! The third rule is the AUTHORIZATION of that credentialed push, which is the channel's
//! own resource policy — the sub-resource `PutChannelPolicy` attaches. A resource policy
//! gates the data plane of the resource it is attached to, read for the caller that plane
//! presents: a verified push is an identity of the account this emulator serves, so an
//! explicit `Deny` that reaches it (the push action on the addressed channel's ARN, with
//! every dimension the evaluator cannot judge excluding nothing) refuses the push `403`
//! with the data-plane access-denied envelope, while anything else leaves it authorized —
//! a resource policy's silence withdraws nothing from such a caller, whose grant comes
//! from an identity policy this emulator never sees. Its rows differ along the SHAPE of the
//! document — the effect, the action pattern, the resource pattern, the principal, whether
//! a dimension is inverted, conditional or absent, and whether `Statement` is one object or
//! a list — crossed with the write methods; two further rows of the same rule follow the
//! document through attach, read-back, replace and delete, and pin that the channel's
//! document decides the channel's plane and not an origin endpoint's.

use serde_json::{json, Value};

use crate::inverted_deny_statements::{ACCESS_DENIED_CODE, ACCESS_DENIED_MESSAGE};
use crate::rejection_rule_and_negative_paths::{
    grant_policy, split_url, Emulator, DECLARED_PAYLOAD_HASH,
};
// The header a push declares the payload hash its signature covers in, and the digest a
// caller that hashed its payload declares: both from the tree's one home for them
// (`service_common::signed_payload_hash`), so neither is written a second time here.
use ::service_common::signed_payload_hash::{payload_digest, CONTENT_SHA256_HEADER};

/// The channel group every fixture hangs under. Nothing in the rule depends on it.
const GROUP: &str = "pub-group";

/// The channel the egress rows' endpoints hang under. Its input type is `CMAF`, which the
/// container types these rows use all accept.
const EGRESS_CHANNEL: &str = "pub-channel";

/// One egress row: a manifest family, a container type that serves it, and the suffix the
/// family's URL ends in.
///
/// `pub(crate)` with [`EGRESS_ROWS`], because it is the ONE catalog of this service's
/// manifest families in this crate's suites: `published_data_plane_addressing` sweeps the
/// announced URL of every family over the same rows rather than carrying a second copy of
/// them, so a change to the model's container/family pairings lands in one place.
pub(crate) struct EgressRow {
    pub(crate) label: &'static str,
    pub(crate) endpoint: &'static str,
    pub(crate) container: &'static str,
    pub(crate) family: &'static str,
    pub(crate) manifest: &'static str,
    pub(crate) suffix: &'static str,
}

/// Every manifest family an origin endpoint publishes a URL for, each on a container type
/// that serves it.
///
/// Source: the `CreateOriginEndpoint` input members `HlsManifests`,
/// `LowLatencyHlsManifests`, `DashManifests` and `MssManifests`
/// (`smithy_query query="operation" operation="CreateOriginEndpoint"`), the `ContainerType`
/// enum (`CMAF | ISM | TS`), and the container/family pairs the model's
/// `ValidationExceptionType` refuses — `TS_CONTAINER_TYPE_WITH_DASH_MANIFEST`,
/// `TS_CONTAINER_TYPE_WITH_MSS_MANIFEST`, `CMAF_CONTAINER_TYPE_WITH_MSS_MANIFEST`,
/// `ISM_CONTAINER_TYPE_WITH_HLS_MANIFEST`, `ISM_CONTAINER_TYPE_WITH_LL_HLS_MANIFEST` and
/// `ISM_CONTAINER_TYPE_WITH_DASH_MANIFEST` — which leave exactly these pairings. The HLS
/// row is the one a recording covers; the other three are what the rule also has to hold
/// for.
pub(crate) const EGRESS_ROWS: &[EgressRow] = &[
    EgressRow {
        label: "HLS on a TS endpoint",
        endpoint: "ep-hls",
        container: "TS",
        family: "HlsManifests",
        manifest: "index",
        suffix: ".m3u8",
    },
    EgressRow {
        label: "low-latency HLS on a CMAF endpoint",
        endpoint: "ep-llhls",
        container: "CMAF",
        family: "LowLatencyHlsManifests",
        manifest: "low",
        suffix: ".m3u8",
    },
    EgressRow {
        label: "DASH on a CMAF endpoint",
        endpoint: "ep-dash",
        container: "CMAF",
        family: "DashManifests",
        manifest: "dash",
        suffix: ".mpd",
    },
    EgressRow {
        label: "MSS on an ISM endpoint",
        endpoint: "ep-mss",
        container: "ISM",
        family: "MssManifests",
        manifest: "smooth",
        suffix: ".ism/Manifest",
    },
];

/// The methods the egress data plane serves, each with the action it is authorized against:
/// `mediapackagev2:GetObject` for a `GET` and `mediapackagev2:GetHeadObject` for a `HEAD`,
/// the actions MediaPackage's own endpoint-policy examples grant.
const EGRESS_METHODS: &[(&str, &str)] = &[
    ("GET", "mediapackagev2:GetObject"),
    ("HEAD", "mediapackagev2:GetHeadObject"),
];

/// The published URL of the one manifest a response's `family` carries.
///
/// `pub(crate)` for the same reason the client is: `origin_endpoint_reset_content_scope`
/// addresses published manifest URLs through this one rather than carrying a second copy.
pub(crate) fn manifest_url(created: &Value, family: &str) -> String {
    created
        .get(family)
        .and_then(Value::as_array)
        .and_then(|manifests| manifests.first())
        .and_then(|manifest| manifest.get("Url"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{family} must publish a manifest URL, got {created}"))
        .to_string()
}

/// The path of a sibling object under the same origin endpoint as `manifest_path` — a
/// segment beside the manifest, so the gate cannot be keyed to the manifest's own name.
///
/// `pub(crate)`: shared with `origin_endpoint_reset_content_scope`, which probes the same
/// pair of objects across a reset.
pub(crate) fn sibling_object(manifest_path: &str) -> String {
    let parent = manifest_path
        .rsplit_once('/')
        .map(|(parent, _object)| parent)
        .unwrap_or_default();
    format!("{parent}/segment_1.ts")
}

/// Create the channel group and the channel the egress rows hang under, and report the
/// group's published egress domain.
async fn egress_fixtures(emulator: &Emulator) -> String {
    let group = emulator.create_group(GROUP, json!({})).await;
    assert_eq!(
        group.status, 200,
        "the channel group must be created, got {} with body {}",
        group.status, group.body
    );
    let egress_domain = group.string("EgressDomain").to_string();
    assert!(
        egress_domain.contains(".egress."),
        "the group must publish an egress domain, got {}",
        group.body
    );
    let channel = emulator
        .create_channel(GROUP, EGRESS_CHANNEL, json!({"InputType": "CMAF"}))
        .await;
    assert_eq!(
        channel.status, 200,
        "the channel must be created, got {} with body {}",
        channel.status, channel.body
    );
    egress_domain
}

/// Every manifest family's published URL is gated by the endpoint's resource policy: `403`
/// for an anonymous fetch of any object under the endpoint until the policy grants the
/// action the method needs, `404` once it does.
#[tokio::test]
async fn every_published_manifest_url_is_gated_by_the_endpoints_resource_policy() {
    let emulator = Emulator::new();
    let egress_domain = egress_fixtures(&emulator).await;

    for row in EGRESS_ROWS {
        let label = row.label;
        // The family is a row's value, so the member it names is set on the body rather
        // than written as a literal key.
        let mut body = json!({"ContainerType": row.container});
        body[row.family] = json!([{"ManifestName": row.manifest}]);
        let created = emulator
            .create_endpoint(GROUP, EGRESS_CHANNEL, row.endpoint, body)
            .await;
        assert_eq!(
            created.status, 200,
            "case {label:?}: the origin endpoint must be created, got {} with body {}",
            created.status, created.body
        );
        let url = manifest_url(&created.json, row.family);
        assert_eq!(
            url,
            format!(
                "https://{egress_domain}/out/v1/{GROUP}/{EGRESS_CHANNEL}/{}/{}{}",
                row.endpoint, row.manifest, row.suffix
            ),
            "case {label:?}: the published URL must be the group's egress domain plus this \
             resource path, got {url}"
        );
        let (host, manifest_path) = split_url(&url);
        let segment_path = sibling_object(&manifest_path);
        let objects = [
            ("the published manifest", manifest_path.as_str()),
            ("a segment beside it", segment_path.as_str()),
        ];
        let policy_path = format!(
            "/channelGroup/{GROUP}/channel/{EGRESS_CHANNEL}/originEndpoint/{}/policy",
            row.endpoint
        );

        // Before any grant: refused, whichever object and whichever method, and the refusal
        // says access is denied rather than reporting the endpoint as empty.
        for (object, path) in objects {
            for (method, _action) in EGRESS_METHODS {
                let answer = emulator
                    .send(method, path, None, &host, false, &[])
                    .await;
                assert_eq!(
                    answer.status, 403,
                    "case {label:?} / {object} / {method} with no policy attached: expected \
                     HTTP 403, got {} with body {}",
                    answer.status, answer.body
                );
                assert!(
                    answer.body.to_lowercase().contains("access denied"),
                    "case {label:?} / {object} / {method} with no policy attached: the refusal \
                     must say access denied, got {}",
                    answer.body
                );
            }
        }

        // With the action a method needs granted to everyone: authorized, so the object
        // lookup answers — nothing is packaged, which is a 404 and no longer a 403.
        for (method, action) in EGRESS_METHODS {
            let granted = emulator
                .call(
                    "POST",
                    &policy_path,
                    Some(json!({"Policy": grant_policy(action)})),
                )
                .await;
            assert_eq!(
                granted.status, 200,
                "case {label:?} / {method}: the grant of {action} must be stored, got {} with \
                 body {}",
                granted.status, granted.body
            );
            for (object, path) in objects {
                let answer = emulator
                    .send(method, path, None, &host, false, &[])
                    .await;
                assert_eq!(
                    answer.status, 404,
                    "case {label:?} / {object} / {method} once the policy grants {action}: \
                     expected HTTP 404, got {} with body {}",
                    answer.status, answer.body
                );
            }
        }
    }
}

/// The channels the ingest rows push to: the input types from the model's `InputType` enum
/// that receive ingest of their own (`CMAF | HLS`). `MULTIVIEW` publishes no ingest URL at
/// all — the model's `InputType` doc says such a channel "receives no ingest of its own" —
/// so it has no row here; `multiview_channel_ingest.rs` covers it.
const INGEST_CHANNELS: &[(&str, &str)] = &[("in-cmaf", "CMAF"), ("in-hls", "HLS")];

/// The methods the ingest data plane serves: a contributing encoder writes a segment with
/// either of them.
const INGEST_METHODS: &[&str] = &["PUT", "POST"];

/// Every ingest URL a channel publishes answers an unauthenticated push with `403` and an
/// access-denied body — for every channel, every endpoint index in its redundant pair, and
/// either write method.
#[tokio::test]
async fn every_published_ingest_url_refuses_an_unauthenticated_push() {
    let emulator = Emulator::new();
    let group = emulator.create_group(GROUP, json!({})).await;
    assert_eq!(
        group.status, 200,
        "the channel group must be created, got {} with body {}",
        group.status, group.body
    );

    let mut seen: Vec<String> = Vec::new();
    for (channel, input_type) in INGEST_CHANNELS {
        let created = emulator
            .create_channel(GROUP, channel, json!({"InputType": input_type}))
            .await;
        assert_eq!(
            created.status, 200,
            "case {channel:?}: the channel must be created, got {} with body {}",
            created.status, created.body
        );
        let endpoints = created
            .json
            .get("IngestEndpoints")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert!(
            endpoints.len() >= 2,
            "case {channel:?}: a channel publishes a redundant pair of ingest endpoints, got {}",
            created.body
        );
        for (index, endpoint) in endpoints.iter().enumerate() {
            let url = endpoint
                .get("Url")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {channel:?}: ingest endpoint {index} has no Url"));
            assert!(
                !seen.iter().any(|already| already == url),
                "case {channel:?} / ingest endpoint {index}: every published ingest URL must be \
                 its own, got {url} twice"
            );
            seen.push(url.to_string());
            let (host, path) = split_url(url);
            let object = format!("{path}/0.mp4");
            for method in INGEST_METHODS {
                let answer = emulator
                    .send(
                        method,
                        &object,
                        Some(json!({"segment": "bytes"})),
                        &host,
                        false,
                        &[],
                    )
                    .await;
                assert_eq!(
                    answer.status, 403,
                    "case {channel:?} / ingest endpoint {index} / {method} with no credential: \
                     expected HTTP 403, got {} with body {}",
                    answer.status, answer.body
                );
                assert!(
                    answer.body.to_lowercase().contains("access denied"),
                    "case {channel:?} / ingest endpoint {index} / {method} with no credential: \
                     the refusal must say access denied, got {}",
                    answer.body
                );
            }
        }
    }
}

/// The bytes every row of the declaration table pushes. Short, because what those rows
/// differ along is the DECLARATION about these bytes and not their size, which
/// `rejection_rule_and_negative_paths` owns.
const PUSHED_BODY: &str = "one CMAF segment";

/// One row of the declaration table: what a push says its signature covers, and whether the
/// plane can hold that signature to the request as presented.
struct Declaration {
    label: &'static str,
    /// The value of [`CONTENT_SHA256_HEADER`], or `None` for a push that declares nothing at
    /// all — what a caller signing with a generic SigV4 signer sends.
    declared: Option<String>,
    /// Whether the push is served (`true`) or refused in the signature class (`false`).
    covers_the_request: bool,
}

/// Every declaration a push can carry about [`PUSHED_BODY`].
///
/// The two markers are SigV4's own, the ones a streaming caller sends: `UNSIGNED-PAYLOAD`
/// for a payload the signature leaves out, and `STREAMING-AWS4-HMAC-SHA256-PAYLOAD` for one
/// signed chunk by chunk. The whole marker set is pinned where it is read
/// (`service_common::signed_payload_hash`).
fn declarations() -> Vec<Declaration> {
    let digest = payload_digest(PUSHED_BODY.as_bytes());
    // One character of that digest altered: still a digest, and not this body's.
    let altered = match digest.strip_prefix('a') {
        Some(rest) => format!("b{rest}"),
        None => format!("a{}", &digest[1..]),
    };
    vec![
        Declaration {
            label: "no declaration at all",
            declared: None,
            covers_the_request: false,
        },
        Declaration {
            label: "an empty declaration",
            declared: Some(String::new()),
            covers_the_request: false,
        },
        Declaration {
            label: "the unsigned-payload marker",
            declared: Some("UNSIGNED-PAYLOAD".to_string()),
            covers_the_request: true,
        },
        Declaration {
            label: "the streaming-payload marker",
            declared: Some("STREAMING-AWS4-HMAC-SHA256-PAYLOAD".to_string()),
            covers_the_request: true,
        },
        Declaration {
            label: "the digest of the body pushed",
            declared: Some(digest),
            covers_the_request: true,
        },
        Declaration {
            label: "that digest with one character altered",
            declared: Some(altered),
            covers_the_request: false,
        },
        Declaration {
            label: "the digest of other bytes",
            declared: Some(payload_digest(b"")),
            covers_the_request: false,
        },
        Declaration {
            label: "a value that is neither a marker nor a digest",
            declared: Some("sha256".to_string()),
            covers_the_request: false,
        },
        Declaration {
            // Shaped like a marker and not one of the finite set SigV4 defines, so it
            // declares nothing rather than covering everything.
            label: "a hyphenated word that is not one of the markers",
            declared: Some("STREAMING-SOMETHING-ELSE".to_string()),
            covers_the_request: false,
        },
    ]
}

/// A credentialed push is served only while the payload hash it declares is one the plane
/// can hold its signature to; every other declaration earns the signature refusal, which is
/// `403` with a body that names the signature and is NOT the body a push presenting no
/// credential gets.
#[tokio::test]
async fn a_credentialed_push_is_held_to_the_payload_hash_its_signature_covers() {
    let emulator = Emulator::new();
    let group = emulator.create_group(GROUP, json!({})).await;
    assert_eq!(
        group.status, 200,
        "the channel group must be created, got {} with body {}",
        group.status, group.body
    );
    let (channel, input_type) = INGEST_CHANNELS[0];
    let created = emulator
        .create_channel(GROUP, channel, json!({"InputType": input_type}))
        .await;
    assert_eq!(
        created.status, 200,
        "the channel must be created, got {} with body {}",
        created.status, created.body
    );
    let url = created
        .json
        .get("IngestEndpoints")
        .and_then(Value::as_array)
        .and_then(|endpoints| endpoints.first())
        .and_then(|endpoint| endpoint.get("Url"))
        .and_then(Value::as_str)
        .expect("a channel publishes ingest URLs")
        .to_string();
    let (host, path) = split_url(&url);

    // The answer a push presenting NO credential gets, which every refusal below has to be
    // distinguishable from: the service's own access-denied body.
    let unauthenticated = emulator
        .send_raw(
            "PUT",
            &format!("{path}/unauthenticated.mp4"),
            PUSHED_BODY.to_string(),
            &host,
            false,
            &[],
        )
        .await;
    assert_eq!(
        unauthenticated.status, 403,
        "case \"no credential at all\": expected HTTP 403, got {} with body {}",
        unauthenticated.status, unauthenticated.body
    );

    for (index, declaration) in declarations().iter().enumerate() {
        for method in INGEST_METHODS {
            let case = format!("{} / {method}", declaration.label);
            let headers: Vec<(&str, &str)> = declaration
                .declared
                .iter()
                .map(|value| (CONTENT_SHA256_HEADER, value.as_str()))
                .collect();
            let answer = emulator
                .send_raw(
                    method,
                    &format!("{path}/{index}-{method}.mp4"),
                    PUSHED_BODY.to_string(),
                    &host,
                    true,
                    &headers,
                )
                .await;
            if declaration.covers_the_request {
                assert_eq!(
                    answer.status, 200,
                    "case {case:?}: a push whose signature covers the body that arrived must be \
                     served, got {} with body {}",
                    answer.status, answer.body
                );
                continue;
            }
            assert_eq!(
                answer.status, 403,
                "case {case:?}: a push whose signature covers no payload this plane can hold it \
                 to must be refused HTTP 403, got {} with body {}",
                answer.status, answer.body
            );
            assert!(
                answer.body.to_lowercase().contains("signature"),
                "case {case:?}: the refusal must name the signature it would not accept, got {}",
                answer.body
            );
            assert_ne!(
                answer.body, unauthenticated.body,
                "case {case:?}: the signature refusal must not answer the same body as a push \
                 that presented no credential at all, got {}",
                answer.body
            );
        }
    }
}

/// The egress half is NOT held to a payload hash: a fetch carries no payload to declare one
/// of, so a credentialed fetch declaring nothing is answered by the endpoint's resource
/// policy exactly as an anonymous one is — refused with the access-denied body before the
/// grant, and taken to the object lookup (`404`, nothing packaged) after it.
#[tokio::test]
async fn a_credentialed_egress_fetch_is_gated_by_the_policy_rather_than_by_a_payload_hash() {
    let emulator = Emulator::new();
    let egress_domain = egress_fixtures(&emulator).await;
    let row = &EGRESS_ROWS[0];
    let mut body = json!({"ContainerType": row.container});
    body[row.family] = json!([{"ManifestName": row.manifest}]);
    let created = emulator
        .create_endpoint(GROUP, EGRESS_CHANNEL, row.endpoint, body)
        .await;
    assert_eq!(
        created.status, 200,
        "the origin endpoint must be created, got {} with body {}",
        created.status, created.body
    );
    let url = manifest_url(&created.json, row.family);
    let (host, path) = split_url(&url);
    assert_eq!(
        host, egress_domain,
        "the manifest must be published on the group's egress domain, got {url}"
    );

    let anonymous = emulator.send("GET", &path, None, &host, false, &[]).await;
    let credentialed = emulator.send("GET", &path, None, &host, true, &[]).await;
    assert_eq!(
        (credentialed.status, credentialed.body.as_str()),
        (anonymous.status, anonymous.body.as_str()),
        "case \"before any grant\": a credentialed fetch declaring no payload hash must be \
         answered by the policy exactly as an anonymous one is, got {} with body {}",
        credentialed.status,
        credentialed.body
    );
    assert!(
        credentialed.body.to_lowercase().contains("access denied"),
        "case \"before any grant\": the refusal must say access denied, got {}",
        credentialed.body
    );

    let granted = emulator
        .call(
            "POST",
            &format!(
                "/channelGroup/{GROUP}/channel/{EGRESS_CHANNEL}/originEndpoint/{}/policy",
                row.endpoint
            ),
            Some(json!({"Policy": grant_policy("mediapackagev2:GetObject")})),
        )
        .await;
    assert_eq!(
        granted.status, 200,
        "the grant must be stored, got {} with body {}",
        granted.status, granted.body
    );
    let credentialed = emulator.send("GET", &path, None, &host, true, &[]).await;
    assert_eq!(
        credentialed.status, 404,
        "case \"once the policy grants GetObject\": an authorized fetch with nothing packaged \
         expected HTTP 404, got {} with body {}",
        credentialed.status, credentialed.body
    );
}

// ---------------------------------------------------------------------------------------
// The third rule: the channel's own resource policy authorizes the credentialed push.
// ---------------------------------------------------------------------------------------

/// The channel the policy rows push to, and a second one so a row can name a REAL ARN of a
/// channel the push does not address — and so the sibling channel's ingest can be shown
/// untouched by a document attached next door.
const POLICY_CHANNEL: &str = "pol-channel";
const POLICY_OTHER_CHANNEL: &str = "pol-other-channel";

/// An origin endpoint under the gated channel, for the row that separates the channel's
/// plane from the endpoint's.
const POLICY_ENDPOINT: &str = "pol-endpoint";

/// The action a push to a channel's ingest data plane is authorized against. Source: the
/// ingest seam's own constant (`crate::service::INGEST_PUT_ACTION`), the action
/// MediaPackage's channel-policy examples grant.
const INGEST_ACTION: &str = "mediapackagev2:PutObject";

/// Another action of the same service, for the rows that deny or grant something this push
/// does not need. Source: the egress seam's `crate::service::EGRESS_GET_ACTION`.
const OTHER_ACTION: &str = "mediapackagev2:GetObject";

/// The account every resource this emulator serves belongs to, and therefore the account a
/// credential the emulator verified belongs to.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// A role in ANOTHER account: a principal this caller is not.
const OTHER_ACCOUNT_ROLE: &str = "arn:aws:iam::123456789012:role/contributor";

/// The principal a credential this emulator verified speaks for — the tree's one
/// definition of it (`service_common::caller_principal::ambient_user_arn`), which is also
/// what the ingest gate judges a statement's `Principal` against.
fn calling_principal() -> String {
    service_common::caller_principal::ambient_user_arn()
}

// The envelope a data-plane refusal with no authorization behind it carries — the `code`
// and the one `message` sentence the service answers with, carrying nothing from the
// request — is imported above from the suite that owns this crate's one spelling of it.

/// What a row's statements are written against: the ARN of the channel the pushed URL
/// names, and the ARN of a channel it does not.
struct PolicySubject<'a> {
    arn: &'a str,
    other_arn: &'a str,
}

/// One row: a whole policy document, and whether it refuses the push.
struct PolicyRow {
    label: &'static str,
    document: fn(&PolicySubject<'_>) -> Value,
    /// `true` when an explicit `Deny` reaches the push, so it is refused `403`; `false`
    /// when nothing in the document denies it, so the credentialed push is recorded.
    denies: bool,
}

/// A policy document carrying `statements`, with the version IAM dates its grammar by.
fn policy_document(statements: Value) -> Value {
    json!({"Version": "2012-10-17", "Statement": statements})
}

/// The documents a channel can carry, and what each means for a credentialed push.
///
/// The denying group states an explicit `Deny` that nothing the evaluator reads rules this
/// push out of; the authorizing group denies something else, aims its `Deny` at a principal
/// this caller is not, or states no `Deny` at all.
const POLICY_ROWS: &[PolicyRow] = &[
    PolicyRow {
        label: "a plain Deny of the push action to everyone",
        document: |_subject| {
            policy_document(json!([
                {"Effect": "Deny", "Principal": "*", "Action": INGEST_ACTION}
            ]))
        },
        denies: true,
    },
    PolicyRow {
        label: "a Deny of the push action scoped to this channel's ARN",
        document: |subject| {
            policy_document(json!([{
                "Effect": "Deny",
                "Principal": "*",
                "Action": INGEST_ACTION,
                "Resource": subject.arn,
            }]))
        },
        denies: true,
    },
    PolicyRow {
        label: "a Deny whose Action is the service wildcard",
        document: |_subject| {
            policy_document(json!([
                {"Effect": "Deny", "Principal": "*", "Action": "mediapackagev2:*"}
            ]))
        },
        denies: true,
    },
    PolicyRow {
        label: "a Deny whose Action and Resource are both the bare wildcard",
        document: |_subject| {
            policy_document(json!([
                {"Effect": "Deny", "Principal": "*", "Action": "*", "Resource": "*"}
            ]))
        },
        denies: true,
    },
    PolicyRow {
        label: "a Deny scoped by a Resource pattern that covers this channel",
        document: |_subject| {
            policy_document(json!([{
                "Effect": "Deny",
                "Principal": "*",
                "Action": INGEST_ACTION,
                "Resource": format!("arn:aws:mediapackagev2:*:*:channelGroup/{GROUP}/channel/*"),
            }]))
        },
        denies: true,
    },
    PolicyRow {
        label: "a Deny aimed at this account's root ARN",
        document: |_subject| {
            policy_document(json!([{
                "Effect": "Deny",
                "Principal": {"AWS": format!("arn:aws:iam::{ACCOUNT}:root")},
                "Action": INGEST_ACTION,
            }]))
        },
        denies: true,
    },
    PolicyRow {
        label: "a Deny aimed at this account's bare id",
        document: |_subject| {
            policy_document(json!([{
                "Effect": "Deny",
                "Principal": {"AWS": ACCOUNT},
                "Action": INGEST_ACTION,
            }]))
        },
        denies: true,
    },
    PolicyRow {
        label: "a Deny aimed at the principal a verified credential speaks for",
        document: |_subject| {
            policy_document(json!([{
                "Effect": "Deny",
                "Principal": {"AWS": calling_principal()},
                "Action": INGEST_ACTION,
            }]))
        },
        denies: true,
    },
    PolicyRow {
        label: "a Deny listing this account's root beside another account's role",
        document: |_subject| {
            policy_document(json!([{
                "Effect": "Deny",
                "Principal": {"AWS": [
                    OTHER_ACCOUNT_ROLE,
                    format!("arn:aws:iam::{ACCOUNT}:root"),
                ]},
                "Action": INGEST_ACTION,
            }]))
        },
        denies: true,
    },
    PolicyRow {
        label: "a Deny stated as one Statement object rather than a list",
        document: |_subject| {
            policy_document(json!(
                {"Effect": "Deny", "Principal": "*", "Action": INGEST_ACTION}
            ))
        },
        denies: true,
    },
    PolicyRow {
        label: "a NotAction Deny that excludes only another action",
        document: |_subject| {
            policy_document(json!([
                {"Effect": "Deny", "Principal": "*", "NotAction": OTHER_ACTION}
            ]))
        },
        denies: true,
    },
    PolicyRow {
        label: "a Condition-qualified Deny of the push action",
        document: |_subject| {
            policy_document(json!([{
                "Effect": "Deny",
                "Principal": "*",
                "Action": INGEST_ACTION,
                "Condition": {"IpAddress": {"aws:SourceIp": "203.0.113.0/24"}},
            }]))
        },
        denies: true,
    },
    PolicyRow {
        label: "a Deny of the push action beside an Allow of it",
        document: |_subject| {
            policy_document(json!([
                {"Effect": "Allow", "Principal": "*", "Action": INGEST_ACTION},
                {"Effect": "Deny", "Principal": "*", "Action": INGEST_ACTION},
            ]))
        },
        denies: true,
    },
    PolicyRow {
        label: "a Deny of another action only",
        document: |_subject| {
            policy_document(json!([
                {"Effect": "Deny", "Principal": "*", "Action": OTHER_ACTION}
            ]))
        },
        denies: false,
    },
    PolicyRow {
        label: "a Deny of the push action on another channel",
        document: |subject| {
            policy_document(json!([{
                "Effect": "Deny",
                "Principal": "*",
                "Action": INGEST_ACTION,
                "Resource": subject.other_arn,
            }]))
        },
        denies: false,
    },
    PolicyRow {
        label: "a Deny aimed at another identity of this account",
        document: |_subject| {
            policy_document(json!([{
                "Effect": "Deny",
                "Principal": {"AWS": format!("arn:aws:iam::{ACCOUNT}:role/encoder")},
                "Action": INGEST_ACTION,
            }]))
        },
        denies: false,
    },
    PolicyRow {
        label: "a Deny aimed at a role in another account",
        document: |_subject| {
            policy_document(json!([{
                "Effect": "Deny",
                "Principal": {"AWS": OTHER_ACCOUNT_ROLE},
                "Action": INGEST_ACTION,
            }]))
        },
        denies: false,
    },
    PolicyRow {
        label: "a Deny aimed at a service principal",
        document: |_subject| {
            policy_document(json!([{
                "Effect": "Deny",
                "Principal": {"Service": "cloudfront.amazonaws.com"},
                "Action": INGEST_ACTION,
            }]))
        },
        denies: false,
    },
    PolicyRow {
        label: "a document that grants the push action to everyone",
        document: |subject| {
            policy_document(json!([{
                "Effect": "Allow",
                "Principal": "*",
                "Action": INGEST_ACTION,
                "Resource": subject.arn,
            }]))
        },
        denies: false,
    },
    PolicyRow {
        label: "a document that grants nothing this push needs",
        document: |_subject| {
            policy_document(json!([{
                "Effect": "Allow",
                "Principal": {"AWS": OTHER_ACCOUNT_ROLE},
                "Action": OTHER_ACTION,
            }]))
        },
        denies: false,
    },
    PolicyRow {
        label: "a document whose Statement list is empty",
        document: |_subject| policy_document(json!([])),
        denies: false,
    },
];

/// The URI the channel-policy operations are bound to for one channel.
fn channel_policy_path(channel: &str) -> String {
    format!("/channelGroup/{GROUP}/channel/{channel}/policy")
}

/// The first ingest URL a created channel publishes.
fn first_ingest_url(created: &Value) -> String {
    created
        .get("IngestEndpoints")
        .and_then(Value::as_array)
        .and_then(|endpoints| endpoints.first())
        .and_then(|endpoint| endpoint.get("Url"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("a channel must publish ingest URLs, got {created}"))
        .to_string()
}

/// One created channel: its published ingest URL and its ARN.
struct PolicyFixture {
    url: String,
    arn: String,
}

/// Create the group and the two channels the policy rows use, reporting each channel's
/// published ingest URL and its ARN.
async fn channel_policy_fixtures(emulator: &Emulator) -> (PolicyFixture, PolicyFixture) {
    let group = emulator.create_group(GROUP, json!({})).await;
    assert_eq!(
        group.status, 200,
        "the channel group must be created, got {} with body {}",
        group.status, group.body
    );
    let mut made = Vec::new();
    for name in [POLICY_CHANNEL, POLICY_OTHER_CHANNEL] {
        let created = emulator.create_channel(GROUP, name, json!({})).await;
        assert_eq!(
            created.status, 200,
            "the channel {name} must be created, got {} with body {}",
            created.status, created.body
        );
        made.push(PolicyFixture {
            url: first_ingest_url(&created.json),
            arn: created.string("Arn").to_string(),
        });
    }
    let other = made.pop().expect("two channels were created");
    let gated = made.pop().expect("two channels were created");
    (gated, other)
}

/// Push one object to a published ingest URL, with a credential and the payload-hash
/// declaration a contribution encoder signs.
async fn credentialed_push(
    emulator: &Emulator,
    url: &str,
    method: &str,
    object: &str,
) -> crate::rejection_rule_and_negative_paths::Answer {
    let (host, path) = split_url(url);
    emulator
        .send(
            method,
            &format!("{path}/{object}"),
            Some(json!({"segment": "bytes"})),
            &host,
            true,
            &DECLARED_PAYLOAD_HASH,
        )
        .await
}

/// Every document a channel can carry, against a credentialed push to that channel's
/// published ingest URL.
#[tokio::test]
async fn an_attached_channel_policy_decides_a_credentialed_ingest_push() {
    let emulator = Emulator::new();
    let (gated, other) = channel_policy_fixtures(&emulator).await;

    for method in INGEST_METHODS {
        // The positive control: with no document attached the push is recorded, so every
        // refusal below is a document's doing and not the plane's.
        let answer = credentialed_push(&emulator, &gated.url, method, "0.mp4").await;
        assert_eq!(
            answer.status, 200,
            "case \"no policy at all\" / {method}: a channel with no policy must ingest, got \
             {} with body {}",
            answer.status, answer.body
        );

        for row in POLICY_ROWS {
            let label = row.label;
            let subject = PolicySubject {
                arn: &gated.arn,
                other_arn: &other.arn,
            };
            let policy = (row.document)(&subject).to_string();
            let put = emulator
                .call(
                    "PUT",
                    &channel_policy_path(POLICY_CHANNEL),
                    Some(json!({"Policy": policy})),
                )
                .await;
            assert_eq!(
                put.status, 200,
                "case {label:?} / {method}: the policy must be stored, got {} with body {}",
                put.status, put.body
            );

            let expected = if row.denies { 403 } else { 200 };
            let answer = credentialed_push(&emulator, &gated.url, method, "0.mp4").await;
            assert_eq!(
                answer.status, expected,
                "case {label:?} / {method}: expected HTTP {expected} for a credentialed push \
                 under policy {policy}, got {} with body {}",
                answer.status, answer.body
            );
            if row.denies {
                assert_eq!(
                    (answer.string("code"), answer.string("message")),
                    (ACCESS_DENIED_CODE, ACCESS_DENIED_MESSAGE),
                    "case {label:?} / {method}: the refusal must be the data plane's \
                     access-denied envelope, got {}",
                    answer.body
                );
            }
        }

        // The gate follows the stored document rather than this suite's order: clearing it
        // restores the push for the next method's control.
        let cleared = emulator
            .call("DELETE", &channel_policy_path(POLICY_CHANNEL), None)
            .await;
        assert_eq!(
            cleared.status, 200,
            "case \"clearing the policy\" / {method}: the delete must succeed, got {} with \
             body {}",
            cleared.status, cleared.body
        );
    }
}

/// The decision is read from the attached document through its whole lifecycle — attach,
/// read back, replace, delete — and reaches only the channel it is attached to.
#[tokio::test]
async fn the_ingest_gate_follows_the_attached_document_and_only_that_channel() {
    let emulator = Emulator::new();
    let (gated, other) = channel_policy_fixtures(&emulator).await;

    let denying = policy_document(json!([{
        "Effect": "Deny",
        "Principal": "*",
        "Action": INGEST_ACTION,
        "Resource": gated.arn,
    }]))
    .to_string();
    let put = emulator
        .call(
            "PUT",
            &channel_policy_path(POLICY_CHANNEL),
            Some(json!({"Policy": denying.clone()})),
        )
        .await;
    assert_eq!(
        put.status, 200,
        "the denying policy must be stored, got {} with body {}",
        put.status, put.body
    );

    // The document the gate reads is the one a caller can read back.
    let got = emulator
        .call("GET", &channel_policy_path(POLICY_CHANNEL), None)
        .await;
    assert_eq!(
        got.status, 200,
        "case \"attached\": the policy must be reported back, got {} with body {}",
        got.status, got.body
    );
    assert_eq!(
        got.string("Policy"),
        denying,
        "case \"attached\": the stored document must be reported byte for byte, got {}",
        got.body
    );

    let answer = credentialed_push(&emulator, &gated.url, "PUT", "1.mp4").await;
    assert_eq!(
        answer.status, 403,
        "case \"attached\": a push to the denied channel expected HTTP 403, got {} with body {}",
        answer.status, answer.body
    );
    // A sibling channel carries no document of its own, so nothing denies its push.
    let answer = credentialed_push(&emulator, &other.url, "PUT", "1.mp4").await;
    assert_eq!(
        answer.status, 200,
        "case \"attached\": the sibling channel must keep ingesting, got {} with body {}",
        answer.status, answer.body
    );

    // Replacing the document replaces the decision.
    let permissive = policy_document(json!([
        {"Effect": "Deny", "Principal": "*", "Action": OTHER_ACTION}
    ]))
    .to_string();
    let replaced = emulator
        .call(
            "PUT",
            &channel_policy_path(POLICY_CHANNEL),
            Some(json!({"Policy": permissive})),
        )
        .await;
    assert_eq!(
        replaced.status, 200,
        "the replacing policy must be stored, got {} with body {}",
        replaced.status, replaced.body
    );
    let answer = credentialed_push(&emulator, &gated.url, "PUT", "1.mp4").await;
    assert_eq!(
        answer.status, 200,
        "case \"replaced by a Deny of another action\": expected HTTP 200, got {} with body {}",
        answer.status, answer.body
    );

    // Re-attaching and then deleting it leaves the push answered the way a channel that
    // never carried a document is.
    let put = emulator
        .call(
            "PUT",
            &channel_policy_path(POLICY_CHANNEL),
            Some(json!({"Policy": denying})),
        )
        .await;
    assert_eq!(
        put.status, 200,
        "the denying policy must be stored again, got {} with body {}",
        put.status, put.body
    );
    let answer = credentialed_push(&emulator, &gated.url, "PUT", "1.mp4").await;
    assert_eq!(
        answer.status, 403,
        "case \"re-attached\": expected HTTP 403, got {} with body {}",
        answer.status, answer.body
    );
    let deleted = emulator
        .call("DELETE", &channel_policy_path(POLICY_CHANNEL), None)
        .await;
    assert_eq!(
        deleted.status, 200,
        "the delete must succeed, got {} with body {}",
        deleted.status, deleted.body
    );
    let got = emulator
        .call("GET", &channel_policy_path(POLICY_CHANNEL), None)
        .await;
    assert_eq!(
        got.status, 404,
        "case \"deleted\": the policy must be gone, got {} with body {}",
        got.status, got.body
    );
    let answer = credentialed_push(&emulator, &gated.url, "PUT", "1.mp4").await;
    assert_eq!(
        answer.status, 200,
        "case \"deleted\": the push must be authorized again, got {} with body {}",
        answer.status, answer.body
    );
}

/// A document gates the data plane of the resource it is attached to and no other: a
/// channel-wide `Deny` decides that channel's ingest, while an egress fetch is decided by
/// the origin endpoint's own document.
#[tokio::test]
async fn a_channel_policy_does_not_decide_an_egress_fetch() {
    let emulator = Emulator::new();
    let (gated, _other) = channel_policy_fixtures(&emulator).await;
    let row = &EGRESS_ROWS[0];
    let mut body = json!({"ContainerType": row.container});
    body[row.family] = json!([{"ManifestName": row.manifest}]);
    let created = emulator
        .create_endpoint(GROUP, POLICY_CHANNEL, POLICY_ENDPOINT, body)
        .await;
    assert_eq!(
        created.status, 200,
        "the origin endpoint must be created, got {} with body {}",
        created.status, created.body
    );
    let url = manifest_url(&created.json, row.family);

    // Everything denied on the CHANNEL, and the endpoint's own document granting the fetch.
    let channel_deny = policy_document(json!([
        {"Effect": "Deny", "Principal": "*", "Action": "*", "Resource": "*"}
    ]))
    .to_string();
    let put = emulator
        .call(
            "PUT",
            &channel_policy_path(POLICY_CHANNEL),
            Some(json!({"Policy": channel_deny})),
        )
        .await;
    assert_eq!(
        put.status, 200,
        "the channel policy must be stored, got {} with body {}",
        put.status, put.body
    );
    let granted = emulator
        .call(
            "POST",
            &format!(
                "/channelGroup/{GROUP}/channel/{POLICY_CHANNEL}/originEndpoint/\
                 {POLICY_ENDPOINT}/policy"
            ),
            Some(json!({"Policy": grant_policy("mediapackagev2:GetObject")})),
        )
        .await;
    assert_eq!(
        granted.status, 200,
        "the endpoint policy must be stored, got {} with body {}",
        granted.status, granted.body
    );

    let (host, path) = split_url(&url);
    let fetched = emulator.send("GET", &path, None, &host, false, &[]).await;
    assert_eq!(
        fetched.status, 404,
        "case \"a channel-wide Deny\": the endpoint's own grant must still authorize the fetch \
         (nothing packaged, so 404), got {} with body {}",
        fetched.status, fetched.body
    );
    // The same document DOES decide the channel's own plane.
    let answer = credentialed_push(&emulator, &gated.url, "PUT", "2.mp4").await;
    assert_eq!(
        answer.status, 403,
        "case \"a channel-wide Deny\": the push to that channel expected HTTP 403, got {} with \
         body {}",
        answer.status, answer.body
    );
}
