// SPDX-License-Identifier: CC0-1.0

//! The trusted identity propagation configuration a held identity provider carries, end to
//! end over the awsQuery wire.
//!
//! RULE: a SAML or OIDC identity provider holds, beside the document or the URL it was
//! registered with, the trusted identity propagation CONTEXT PROVIDER and the IAM Identity
//! Center INSTANCE a call associated with it — each supplied by the create, each replaced or
//! removed by the update of a provider, each reported unchanged by the read, and each absent
//! on a provider no call associated one with. Whether a provider HAS an instance is what the
//! listing's `IsTrustedIdentityPropagationEnabled` reports for it, so the listing and the
//! read of one provider cannot disagree; the identity store the instance would resolve to is
//! that other service's resource, so the read reports no `IdentityStoreArn`. A request that
//! both supplies one of those settings and asks for its removal is refused as an invalid
//! input parameter and writes nothing.
//!
//! No single recorded request is the specification, so each suite is a TABLE whose rows
//! differ along what the rule generalises over: the kind of provider (SAML, OIDC), whether
//! the create associated a context provider, an instance, both or neither, how the context
//! provider derives its subject (a static type value, a source key) and how many key
//! mappings it carries (none upwards), and which setting an update moves. The awsQuery
//! harness is the one `tests/all/user_lifecycle.rs` owns and every suite in this crate
//! shares.

use smithy_server_runtime::MultiServiceRouter;

use crate::open_id_connect_providers::issuer_of;
use crate::role_lifecycle::{borrowed, optional, param};
use crate::saml_provider_listing::split_element;
use crate::saml_providers::{MetadataForm, expected_arn, metadata_document};
use crate::user_lifecycle::{call, element, elements, error_code, router};

/// An IAM Identity Center instance ARN, in the published form
/// (`identityCenterInstanceArnType`, see the member's own documentation): the instance is a
/// resource of that service, so the value is caller input this suite supplies and the
/// service reports back unchanged.
const INSTANCE_ARN: &str = "arn:aws:sso:::instance/ssoins-1234567890abcdef";

/// A second instance ARN, so a replacement is visible as a replacement.
const OTHER_INSTANCE_ARN: &str = "arn:aws:sso:::instance/ssoins-fedcba09876543210";

/// One context provider configuration a row associates with a provider: the members
/// `ContextProvider` carries (`smithy_query(query="shape", shape="ContextProvider")`).
struct ContextProviderCase {
    case: &'static str,
    /// `ContextProvider$SubjectSourceKey`, the one required member.
    subject_source_key: &'static str,
    /// `ContextProvider$SubjectTypeValue`, "a static value for the subject type".
    subject_type_value: Option<&'static str>,
    /// `ContextProvider$SubjectTypeSourceKey`, mutually exclusive with the value above.
    subject_type_source_key: Option<&'static str>,
    /// `ContextProvider$KeyDefinitionList`, "from 0 to" ten source-to-target mappings.
    key_definitions: &'static [(&'static str, Option<&'static str>)],
}

/// Rows spanning how the subject type is derived (a static value, a source key, neither) and
/// how many key mappings the configuration carries (none, one, several).
const CONTEXT_PROVIDERS: &[ContextProviderCase] = &[
    ContextProviderCase {
        case: "a subject source key alone",
        subject_source_key: "sub",
        subject_type_value: None,
        subject_type_source_key: None,
        key_definitions: &[],
    },
    ContextProviderCase {
        case: "a static subject type and one mapping",
        subject_source_key: "email",
        subject_type_value: Some("user"),
        subject_type_source_key: None,
        key_definitions: &[("groups", Some("aws:groups"))],
    },
    ContextProviderCase {
        case: "a subject type source key and several mappings",
        subject_source_key: "https://idp.example.com/claims/id",
        subject_type_value: None,
        subject_type_source_key: Some("principal_type"),
        key_definitions: &[
            ("department", Some("aws:department")),
            ("cost.center", Some("aws:cost-center")),
            ("team", None),
        ],
    },
];

impl ContextProviderCase {
    /// The request parameters that carry this configuration under `prefix`, as awsQuery
    /// spells a nested structure and the list inside it.
    fn params(&self, prefix: &str) -> Vec<(String, String)> {
        let mut params = vec![(
            format!("{prefix}.SubjectSourceKey"),
            self.subject_source_key.to_string(),
        )];
        if let Some(value) = self.subject_type_value {
            params.push((format!("{prefix}.SubjectTypeValue"), value.to_string()));
        }
        if let Some(key) = self.subject_type_source_key {
            params.push((format!("{prefix}.SubjectTypeSourceKey"), key.to_string()));
        }
        for (position, (source, target)) in self.key_definitions.iter().enumerate() {
            let index = position + 1;
            params.push((
                format!("{prefix}.KeyDefinitionList.member.{index}.SourceKey"),
                source.to_string(),
            ));
            if let Some(target) = target {
                params.push((
                    format!("{prefix}.KeyDefinitionList.member.{index}.TargetKey"),
                    target.to_string(),
                ));
            }
        }
        params
    }

    /// Assert that `reported` — the `ContextProvider` element of a read — carries exactly
    /// this configuration.
    fn assert_reported(&self, case: &str, reported: &str) {
        assert_eq!(
            element(reported, "SubjectSourceKey"),
            self.subject_source_key,
            "case {case:?}: the read must report the subject source key, got {reported}"
        );
        assert_eq!(
            optional(reported, "SubjectTypeValue").as_deref(),
            self.subject_type_value,
            "case {case:?}: the read must report the subject type value, got {reported}"
        );
        assert_eq!(
            optional(reported, "SubjectTypeSourceKey").as_deref(),
            self.subject_type_source_key,
            "case {case:?}: the read must report the subject type source key, got {reported}"
        );
        assert_eq!(
            elements(reported, "SourceKey"),
            self.key_definitions
                .iter()
                .map(|(source, _)| (*source).to_string())
                .collect::<Vec<String>>(),
            "case {case:?}: the read must report every mapping's source key in order, got \
             {reported}"
        );
        assert_eq!(
            elements(reported, "TargetKey"),
            self.key_definitions
                .iter()
                .filter_map(|(_, target)| target.map(str::to_string))
                .collect::<Vec<String>>(),
            "case {case:?}: the read must report the target key of every mapping that names \
             one, got {reported}"
        );
    }
}

// ---------------------------------------------------------------------------
// The two kinds of provider, driven through the same rule
// ---------------------------------------------------------------------------

/// Which kind of identity provider a row is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Provider {
    /// A SAML 2.0 provider: `CreateSAMLProvider`, `GetSAMLProvider`, `ListSAMLProviders`.
    Saml,
    /// An OIDC provider: `CreateOpenIDConnectProvider`, `GetOpenIDConnectProvider`,
    /// `ListOpenIDConnectProviders`.
    OpenIdConnect,
}

impl Provider {
    /// Both kinds, so each suite runs the same rule over each.
    const ALL: &'static [Self] = &[Self::Saml, Self::OpenIdConnect];

    /// Register one provider, associating the settings the row names, and answer the ARN the
    /// create reports.
    async fn create(
        self,
        router: &MultiServiceRouter,
        row: usize,
        context_provider: Option<&ContextProviderCase>,
        instance_arn: Option<&str>,
    ) -> String {
        let mut params: Vec<(String, String)> = match self {
            Self::Saml => {
                let name = format!("Federation{row}");
                vec![
                    ("Name".to_string(), name),
                    (
                        "SAMLMetadataDocument".to_string(),
                        metadata_document(
                            MetadataForm::Entity,
                            &format!("https://idp{row}.example.com/saml"),
                            None,
                        ),
                    ),
                ]
            }
            Self::OpenIdConnect => vec![(
                "Url".to_string(),
                format!("https://oidc{row}.example.com/issuer"),
            )],
        };
        if let Some(context_provider) = context_provider {
            params.extend(context_provider.params("ContextProvider"));
        }
        if let Some(instance_arn) = instance_arn {
            params.push((
                "IdentityCenterInstanceArn".to_string(),
                instance_arn.to_string(),
            ));
        }
        let params: Vec<(&str, &str)> = params
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        let action = match self {
            Self::Saml => "CreateSAMLProvider",
            Self::OpenIdConnect => "CreateOpenIDConnectProvider",
        };
        let (status, body) = call(router, action, &params).await;
        assert_eq!(
            status, 200,
            "case {self:?}/{row}: {action} must succeed, got {status}: {body}"
        );
        match self {
            Self::Saml => element(&body, "SAMLProviderArn"),
            Self::OpenIdConnect => element(&body, "OpenIDConnectProviderArn"),
        }
    }

    /// The read of the provider named by `arn`.
    async fn read(self, router: &MultiServiceRouter, arn: &str) -> String {
        let (action, key) = match self {
            Self::Saml => ("GetSAMLProvider", "SAMLProviderArn"),
            Self::OpenIdConnect => ("GetOpenIDConnectProvider", "OpenIDConnectProviderArn"),
        };
        let (status, body) = call(router, action, &[(key, arn)]).await;
        assert_eq!(
            status, 200,
            "case {arn:?}: {action} must succeed, got {status}: {body}"
        );
        body
    }

    /// The entry the listing reports for the provider named by `arn`.
    async fn listed_entry(self, router: &MultiServiceRouter, arn: &str) -> String {
        let (action, list) = match self {
            Self::Saml => ("ListSAMLProviders", "SAMLProviderList"),
            Self::OpenIdConnect => ("ListOpenIDConnectProviders", "OpenIDConnectProviderList"),
        };
        let (status, body) = call(router, action, &[]).await;
        assert_eq!(
            status, 200,
            "case {arn:?}: {action} must succeed, got {status}: {body}"
        );
        let Some((entries, _)) = split_element(&body, list) else {
            panic!("case {arn:?}: the listing must carry a {list}, got {body}");
        };
        let mut rest = entries;
        while let Some((entry, remainder)) = split_element(rest, "member") {
            if element(entry, "Arn") == arn {
                return entry.to_string();
            }
            rest = remainder;
        }
        panic!("case {arn:?}: the listing must report an entry for it, got {entries}");
    }
}

/// What a provider's read and its listing entry must report for the association: the
/// instance, no identity store at all, and the flag the instance decides.
async fn assert_association(
    router: &MultiServiceRouter,
    provider: Provider,
    case: &str,
    arn: &str,
    instance_arn: Option<&str>,
) {
    let read = provider.read(router, arn).await;
    assert_eq!(
        optional(&read, "IdentityCenterInstanceArn").as_deref(),
        instance_arn,
        "case {case:?}: the read must report the instance the provider is associated with, \
         got {read}"
    );
    assert!(
        elements(&read, "IdentityStoreArn").is_empty(),
        "case {case:?}: the identity store belongs to IAM Identity Center, so the read must \
         report none, got {read}"
    );
    let entry = provider.listed_entry(router, arn).await;
    assert_eq!(
        optional(&entry, "IsTrustedIdentityPropagationEnabled").as_deref(),
        Some(if instance_arn.is_some() { "true" } else { "false" }),
        "case {case:?}: the entry's flag must follow whether an instance is associated, got \
         {entry}"
    );
}

// ---------------------------------------------------------------------------
// What the create associates
// ---------------------------------------------------------------------------

/// RULE: the create of a provider associates the context provider and the Identity Center
/// instance it supplies, the read reports exactly those, and a create supplying neither
/// leaves the provider associated with neither — with the listing's flag following the
/// instance either way.
#[tokio::test]
async fn a_create_associates_the_context_provider_and_instance_it_supplies() {
    let router = router();

    for provider in Provider::ALL {
        let mut row = 0;
        for context_provider in CONTEXT_PROVIDERS {
            for instance_arn in [None, Some(INSTANCE_ARN)] {
                row += 1;
                let case = format!("{provider:?}/{}/{instance_arn:?}", context_provider.case);
                let arn = provider
                    .create(&router, row, Some(context_provider), instance_arn)
                    .await;

                let read = provider.read(&router, &arn).await;
                let Some((reported, _)) = split_element(&read, "ContextProvider") else {
                    panic!("case {case:?}: the read must carry a ContextProvider, got {read}");
                };
                context_provider.assert_reported(&case, reported);
                assert_association(&router, *provider, &case, &arn, instance_arn).await;
            }
        }

        // A create supplying neither setting: the provider carries neither, so neither
        // member is reported and the listing reports the flag off.
        row += 1;
        let case = format!("{provider:?}/neither");
        let arn = provider.create(&router, row, None, None).await;
        let read = provider.read(&router, &arn).await;
        assert!(
            elements(&read, "SubjectSourceKey").is_empty(),
            "case {case:?}: a provider no call configured must report no context provider, \
             got {read}"
        );
        assert_association(&router, *provider, &case, &arn, None).await;
    }
}

// ---------------------------------------------------------------------------
// What the update moves
// ---------------------------------------------------------------------------

/// One `UpdateSAMLProvider` call carrying only what the row asks for.
async fn update_saml_provider(
    router: &MultiServiceRouter,
    arn: &str,
    extra: &[(String, String)],
) -> (u16, String) {
    let mut params = vec![param("SAMLProviderArn", arn)];
    params.extend(extra.iter().cloned());
    call(router, "UpdateSAMLProvider", &borrowed(&params)).await
}

/// RULE: the update of a provider replaces the context provider or the instance it supplies,
/// removes either one the removal flag names, leaves a setting the request says nothing about
/// as it was, and removes nothing a second removal is asked for — with the listing's flag
/// following the instance at every step. The context provider and the provider metadata (the
/// instance association among it) move in SEPARATE requests, which the operation documents,
/// so each step below carries one group only.
#[tokio::test]
async fn an_update_replaces_and_removes_each_association() {
    let router = router();
    let provider = Provider::Saml;

    for (row, context_provider) in CONTEXT_PROVIDERS.iter().enumerate() {
        let case = context_provider.case;
        let arn = provider.create(&router, row, None, None).await;
        assert_association(&router, provider, case, &arn, None).await;

        // Associating the context provider on a provider that carried none.
        let (status, body) = update_saml_provider(
            &router,
            &arn,
            &context_provider.params("ContextProvider"),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the update must succeed, got {status}: {body}"
        );
        let read = provider.read(&router, &arn).await;
        let Some((reported, _)) = split_element(&read, "ContextProvider") else {
            panic!("case {case:?}: the read must carry a ContextProvider, got {read}");
        };
        context_provider.assert_reported(case, reported);
        assert_association(&router, provider, case, &arn, None).await;

        // Associating the instance, in its own request, leaves the context provider as it
        // was and turns the listing's flag on.
        let (status, body) = update_saml_provider(
            &router,
            &arn,
            &[param("IdentityCenterInstanceArn", INSTANCE_ARN)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the association must succeed, got {status}: {body}"
        );
        let read = provider.read(&router, &arn).await;
        let Some((reported, _)) = split_element(&read, "ContextProvider") else {
            panic!("case {case:?}: the context provider must survive, got {read}");
        };
        context_provider.assert_reported(case, reported);
        assert_association(&router, provider, case, &arn, Some(INSTANCE_ARN)).await;

        // Replacing the instance alone leaves the context provider as it was.
        let (status, body) = update_saml_provider(
            &router,
            &arn,
            &[param("IdentityCenterInstanceArn", OTHER_INSTANCE_ARN)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the replacement must succeed, got {status}: {body}"
        );
        let read = provider.read(&router, &arn).await;
        let Some((reported, _)) = split_element(&read, "ContextProvider") else {
            panic!("case {case:?}: the context provider must survive, got {read}");
        };
        context_provider.assert_reported(case, reported);
        assert_association(&router, provider, case, &arn, Some(OTHER_INSTANCE_ARN)).await;

        // Disassociating the instance, twice: removing what the provider no longer holds is
        // served and leaves it holding none.
        for attempt in ["the first removal", "the repeat removal"] {
            let (status, body) = update_saml_provider(
                &router,
                &arn,
                &[param("RemoveIdentityCenterInstance", "true")],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}/{attempt}: the removal must be served, got {status}: {body}"
            );
            assert_association(&router, provider, case, &arn, None).await;
        }

        // With no instance left to associate, the context provider can be removed — twice,
        // since removing what the provider no longer holds has no effect.
        for attempt in ["the first removal", "the repeat removal"] {
            let (status, body) =
                update_saml_provider(&router, &arn, &[param("RemoveContextProvider", "true")])
                    .await;
            assert_eq!(
                status, 200,
                "case {case:?}/{attempt}: the removal must be served, got {status}: {body}"
            );
            let read = provider.read(&router, &arn).await;
            assert!(
                elements(&read, "SubjectSourceKey").is_empty(),
                "case {case:?}/{attempt}: the removed context provider must be reported no \
                 more, got {read}"
            );
            assert_association(&router, provider, case, &arn, None).await;
        }
    }
}

// ---------------------------------------------------------------------------
// The two groups one request may not move at once
// ---------------------------------------------------------------------------

/// RULE: "a single request can change either the context provider or the provider metadata,
/// but not both" — provider metadata being the SAML metadata document, the assertion
/// encryption mode, the private keys and the IAM Identity Center association — and "to remove
/// the context provider, first remove the IAM Identity Center association in a separate
/// request". Each such request is refused 400 `InvalidInput` and changes nothing.
#[tokio::test]
async fn one_request_may_not_move_the_context_provider_and_the_provider_metadata() {
    let router = router();
    let provider = Provider::Saml;
    let context_provider = &CONTEXT_PROVIDERS[2];

    // Rows spanning each member of the provider-metadata group, against each way of asking
    // about the context provider.
    let metadata: Vec<(&str, Vec<(String, String)>)> = vec![
        (
            "the metadata document",
            vec![param(
                "SAMLMetadataDocument",
                &metadata_document(
                    MetadataForm::Entity,
                    "https://idp-replacement.example.com/saml",
                    None,
                ),
            )],
        ),
        (
            "the assertion encryption mode",
            vec![param("AssertionEncryptionMode", "Allowed")],
        ),
        (
            "the Identity Center association",
            vec![param("IdentityCenterInstanceArn", OTHER_INSTANCE_ARN)],
        ),
        (
            "the removal of the Identity Center association",
            vec![param("RemoveIdentityCenterInstance", "true")],
        ),
    ];
    let context: Vec<(&str, Vec<(String, String)>)> = vec![
        (
            "supplying a context provider",
            CONTEXT_PROVIDERS[1].params("ContextProvider"),
        ),
        (
            "removing the context provider",
            vec![param("RemoveContextProvider", "true")],
        ),
    ];

    for (metadata_row, (metadata_case, metadata_params)) in metadata.iter().enumerate() {
        for (context_row, (context_case, context_params)) in context.iter().enumerate() {
            let case = format!("{context_case} with {metadata_case}");
            // A fresh provider each row, carrying both associations, so the refusal is shown
            // to change neither.
            let row = metadata_row * context.len() + context_row;
            let arn = provider
                .create(&router, row, Some(context_provider), Some(INSTANCE_ARN))
                .await;

            let mut extra = context_params.clone();
            extra.extend(metadata_params.iter().cloned());
            let (status, body) = update_saml_provider(&router, &arn, &extra).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected the restriction to refuse the request, got {status}: \
                 {body}"
            );
            assert_eq!(
                error_code(&body),
                "InvalidInput",
                "case {case:?}: expected the modelled awsQuery code, got {body}"
            );
            assert_eq!(
                element(&body, "Message"),
                "A single request can change either the context provider or the provider \
                 metadata, but not both.",
                "case {case:?}: expected the documented restriction's sentence, got {body}"
            );

            let read = provider.read(&router, &arn).await;
            let Some((reported, _)) = split_element(&read, "ContextProvider") else {
                panic!("case {case:?}: the context provider must survive, got {read}");
            };
            context_provider.assert_reported(&case, reported);
            assert_association(&router, provider, &case, &arn, Some(INSTANCE_ARN)).await;

            // The same provider, asked only to remove the context provider: the instance is
            // still associated, so the order the documentation gives is enforced.
            let (status, body) =
                update_saml_provider(&router, &arn, &[param("RemoveContextProvider", "true")])
                    .await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected the removal order to be enforced, got {status}: {body}"
            );
            assert_eq!(
                error_code(&body),
                "InvalidInput",
                "case {case:?}: expected the modelled awsQuery code, got {body}"
            );
            assert_eq!(
                element(&body, "Message"),
                "To remove the context provider, first remove the IAM Identity Center \
                 association in a separate request.",
                "case {case:?}: expected the documented order's sentence, got {body}"
            );
            let read = provider.read(&router, &arn).await;
            assert!(
                split_element(&read, "ContextProvider").is_some(),
                "case {case:?}: the context provider must survive the refusal, got {read}"
            );

            // Taken in the documented order, both removals are served.
            let (status, body) = update_saml_provider(
                &router,
                &arn,
                &[param("RemoveIdentityCenterInstance", "true")],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the association's removal must be served, got {status}: {body}"
            );
            let (status, body) =
                update_saml_provider(&router, &arn, &[param("RemoveContextProvider", "true")])
                    .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the context provider's removal must then be served, got \
                 {status}: {body}"
            );
            let read = provider.read(&router, &arn).await;
            assert!(
                elements(&read, "SubjectSourceKey").is_empty(),
                "case {case:?}: both must be gone once each was removed in turn, got {read}"
            );
            assert_association(&router, provider, &case, &arn, None).await;
        }
    }
}

// ---------------------------------------------------------------------------
// The request that asks for both
// ---------------------------------------------------------------------------

/// One contradictory `UpdateSAMLProvider` request: which setting it both supplies and asks
/// to remove, the parameters that do both, and the sentence it must be refused with.
struct ContradictionCase {
    case: &'static str,
    extra: Vec<(String, String)>,
    expected_message: String,
}

/// RULE: a request that both supplies one of those settings and asks for its removal is
/// refused — HTTP 400, awsQuery code `InvalidInput`, in the one sentence naming the two
/// members — and the provider keeps what it held.
#[tokio::test]
async fn supplying_a_setting_and_asking_for_its_removal_at_once_is_refused() {
    let router = router();
    let provider = Provider::Saml;
    let context_provider = &CONTEXT_PROVIDERS[1];

    let arn = provider
        .create(&router, 1, Some(context_provider), Some(INSTANCE_ARN))
        .await;

    // Rows spanning the two settings that can be supplied and removed at once.
    let mut both_context = context_provider.params("ContextProvider");
    both_context.push(param("RemoveContextProvider", "true"));
    let rows = vec![
        ContradictionCase {
            case: "the context provider",
            extra: both_context,
            expected_message: "You cannot set RemoveContextProvider to true and specify \
                               ContextProvider in the same request."
                .to_string(),
        },
        ContradictionCase {
            case: "the Identity Center instance",
            extra: vec![
                param("IdentityCenterInstanceArn", OTHER_INSTANCE_ARN),
                param("RemoveIdentityCenterInstance", "true"),
            ],
            expected_message: "You cannot set RemoveIdentityCenterInstance to true and \
                               specify IdentityCenterInstanceArn in the same request."
                .to_string(),
        },
    ];

    for row in rows {
        let case = row.case;
        let (status, body) = update_saml_provider(&router, &arn, &row.extra).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the contradiction to be refused, got {status}: {body}"
        );
        assert_eq!(
            error_code(&body),
            "InvalidInput",
            "case {case:?}: expected the modelled awsQuery code, got {body}"
        );
        assert_eq!(
            element(&body, "Message"),
            row.expected_message,
            "case {case:?}: expected the sentence naming both members, got {body}"
        );

        // Nothing moved: the provider still carries what the create associated.
        let read = provider.read(&router, &arn).await;
        let Some((reported, _)) = split_element(&read, "ContextProvider") else {
            panic!("case {case:?}: the context provider must survive, got {read}");
        };
        context_provider.assert_reported(case, reported);
        assert_association(&router, provider, case, &arn, Some(INSTANCE_ARN)).await;
    }
}

// ---------------------------------------------------------------------------
// One account holding providers of both kinds
// ---------------------------------------------------------------------------

/// RULE: the flag is decided per ENTRY, so one account holding providers both with and
/// without an instance reports each entry's own answer — and the OIDC entries keep reporting
/// the issuer they were registered under.
#[tokio::test]
async fn each_listing_entry_reports_its_own_answer() {
    let router = router();

    for provider in Provider::ALL {
        let associated = provider.create(&router, 1, None, Some(INSTANCE_ARN)).await;
        let bare = provider.create(&router, 2, None, None).await;

        assert_association(&router, *provider, "associated", &associated, Some(INSTANCE_ARN))
            .await;
        assert_association(&router, *provider, "bare", &bare, None).await;
    }

    // The listings still address the providers they always did: a SAML provider by the ARN
    // its name derives, an OIDC provider by the issuer its URL derives.
    let (status, saml) = call(&router, "ListSAMLProviders", &[]).await;
    assert_eq!(status, 200, "ListSAMLProviders must succeed, got {saml}");
    assert!(
        elements(&saml, "Arn").contains(&expected_arn("Federation1")),
        "the SAML listing must report the provider created under that name, got {saml}"
    );
    let (status, oidc) = call(&router, "ListOpenIDConnectProviders", &[]).await;
    assert_eq!(
        status, 200,
        "ListOpenIDConnectProviders must succeed, got {oidc}"
    );
    assert!(
        elements(&oidc, "Arn").iter().any(|arn| arn
            .ends_with(&issuer_of("https://oidc1.example.com/issuer"))),
        "the OIDC listing must report the provider created under that issuer, got {oidc}"
    );
}
