Issue-Source: trace-sweep-divergence
Issue-Trace: wafv2-api-key-lifecycle
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: wafv2-api-key-lifecycle wafv2-delete-apikey-nonexistent-rejected
Issue-Shape-Id: com.amazonaws.wafv2#AWSWAF_20190729
Issue-Key: wafv2|CreateAPIKey|2xx->2xx|$.APIKey
Issue-Key: wafv2|ListAPIKeys|2xx->2xx|$.ApplicationIntegrationURL
Issue-Commit: 4b63e9f0fc54c709c95da965f662220242f8d572

# wafv2 API-key surface publishes values that do not have AWS's published form: the minted APIKey token and the CAPTCHA ApplicationIntegrationURL

> _Note: this issue was identified against the code base at commit `4b63e9f0fc54c709c95da965f662220242f8d572`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateAPIKey

## Description
This bundle carries 2 net-new causes, both in the wafv2 API-key / CAPTCHA-integration surface: every operation answers HTTP 200 with the right members present, but two of the values it publishes do not have the form AWS publishes them in, so a client that parses either value gets something it cannot use. Both causes must be closed before this issue is submitted.

Cause 1 of 2: CreateAPIKey mints an APIKey whose rendering is not the form a WAF API key is handed out in.

AWS: Smithy (services/service-com-amazonaws-wafv2-awswaf-20190729/smithy-model): CreateAPIKeyResponse$APIKey -> APIKey, a string with @length(min 1, max 2048) and @pattern(\S); doc: "The generated, encrypted API key. You can copy this for use in your JavaScript CAPTCHA integration." The same shape is reported back by APIKeySummary$APIKey and read by GetDecryptedAPIKey. The model constrains only length and non-whitespace, so for the key's ALPHABET and WIDTH this is recorded behavior only: the fixture does not assert the recorded key literally (a minted token is a per-run value) — it asserts the SHAPE the recorded key has, and the emulator's value fails that shape assertion while the status (200) and the member set match. The requirement is therefore the form itself: a value that is safe to copy verbatim into a JavaScript CAPTCHA integration and into the places that integration carries it (a script attribute, a request parameter), which is what the key's documented use states. Hypothesis: AWS renders the sealed key in a URL/JS-safe alphabet — no '+', '/' or '=' padding — which is why a padded standard-base64 value does not satisfy the shape taken off the recording.

Emulator: the key is rendered as PADDED STANDARD base64 over the alphabet A-Za-z0-9+/ with '=' padding (crate::state::api_key_coder -> base64 STANDARD, used by crate::state::new_api_key), so the minted value contains '+', '/' and trailing '=' and its width is always a multiple of 4 (224 characters for the single-token-domain key the fixture mints). Replay reports $.APIKey: value_mismatch (expected '<shaped-not-asserted>', got 'Fg75rBxaPgk5uI3nV+CZ...jl8='), status 200 -> 200.

Why: a client that copies the key out of CreateAPIKey into its CAPTCHA integration, or into any place the key travels as part of a URL or an unquoted attribute, carries characters that are reserved there ('+' decodes back as a space, '/' is a path separator, '=' is padding a strict reader rejects). The key is opaque and is handed straight back to this service, so the breakage is not a refusal but a key that silently stops round-tripping once anything percent-decodes or re-encodes it — and any client-side or test assertion on the documented key format fails against the emulator while passing against AWS.

Fix: the key MINTING in this service's state, not an operation handler — crate::state::new_api_key and the coder it renders with (crate::state::api_key_coder) must emit the alphabet AWS mints keys in. Because the same coder is the reader, the acceptance side has to move with it: crate::state::api_key_envelope / is_api_key_shaped (the form check DeleteAPIKey and GetDecryptedAPIKey judge a submitted key by) and the rendered-width bookkeeping beside them (api_key_rendered_len and the MIN/MAX envelope bounds, which currently assume 4-characters-per-3-bytes padded groups) must accept and measure the new rendering, so a key minted before the change and one minted after are both still recognised and no key can exceed APIKey's @length(1..2048).

Traces: wafv2-api-key-lifecycle#task#1 (representative, CreateAPIKey) and wafv2-delete-apikey-nonexistent-rejected#task#4 (same cluster, 2 steps).

Cause 2 of 2: ListAPIKeys publishes an ApplicationIntegrationURL that is not WAF's integration-URL form, so nothing in it identifies the account's CAPTCHA integration.

AWS: Smithy: ListAPIKeysResponse$ApplicationIntegrationURL -> OutputUrl (string, unconstrained); doc: "The CAPTCHA application integration URL, for use in your JavaScript implementation." GetWebACL publishes the same value. The model says nothing about the URL's composition, so the form is recorded behavior only: the recording publishes https://<integration-id>.<region>.captcha-sdk.awswaf.com/<integration-id>/ — the FIXED parts being the https scheme, the captcha-sdk.awswaf.com suffix, the region label between the integration id and that suffix, the single path segment and its trailing '/'; the VARIABLE parts being the account's integration id, which appears twice (as the authority's leading label AND as the path segment, the same value in both), and the endpoint's region. The recorded id and the recorded region are the account/endpoint values that fill that template and are NOT the requirement — the template is. This service's own notes already state that form (services/service-com-amazonaws-wafv2-awswaf-20190729/src/state/captcha_integration.rs, module docs: "AWS publishes it as https://<id>.<region>.captcha-sdk.awswaf.com/<id>/").

Emulator: only the PATH half is composed from WAF's form. The authority published is the bare address the request was answered at, so the URL carries neither an integration-id label nor a region label nor the captcha-sdk.awswaf.com suffix (crate::state::application_integration_url: scheme + announced_emulator_authority + integration_path). Replay reports $.ApplicationIntegrationURL: resource_not_identified — expected the documented form (recorded as https://d1bdd7b0ad06.us-west-2.captcha-sdk.awswaf.com/d1bdd7b0ad06/), got https://127.0.0.1:43059/aa730e0b0523/ — status 200 -> 200.

Why: the URL is the one place a client learns its CAPTCHA integration from, and clients read STRUCTURE out of it rather than fetching it blindly: splitting the integration id off the leading label, deriving a content-security-policy or host allow-list entry for the integration domain, or checking that the integration it is about to load is a WAF one. Against the emulator the leading label is an address rather than an id, the id appears in only one of the two places it appears in AWS, and the integration domain is absent, so every one of those derivations yields a wrong value or no value — while a client that merely fetches the URL cannot tell the difference.

Fix: the URL COMPOSITION in this service's state — crate::state::application_integration_url in src/state/captcha_integration.rs — must publish WAF's form: the account's integration id (crate::state::captcha_integration_id) as the authority's leading label, the endpoint's region label, the captcha-sdk.awswaf.com suffix, and that same id as the single path segment with its trailing '/'. The address must still be one this emulator answers on, which is the constraint the module's notes record and which the fix has to satisfy rather than drop: whatever authority is published has to resolve and be served here, and the route that answers the integration (crate::state::addressed_integration / crate::service::captcha_integration) must keep matching the path that is published, so a client following the published URL still loads the integration.

Why: a client relying on either value gets a token it cannot safely carry and an integration URL it cannot parse.

Traces: wafv2-api-key-lifecycle#task#2 (representative, ListAPIKeys), wafv2-delete-apikey-nonexistent-rejected#task#1 and wafv2-delete-apikey-nonexistent-rejected#task#3 (same cluster, 3 steps).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, 292 steps, 281 passed, score 96.2%).

Cause 1 — fixture wafv2-api-key-lifecycle, step task#1, operation CreateAPIKey, verdict mismatch, expected_status 200 / actual_status 200:
  $.APIKey: value_mismatch (expected '<shaped-not-asserted>', got 'Fg75rBxaPgk5uI3nV+CZYSIucl+yk9CiQ6xVqr2gYSVAXS4/Xijq4XPnWu4Btg5F3Oo7q7MvX/RT7E/DdhPXh/UhIVhKWfe+o+lOEpn1qqLtumpUsNwJiSIOB4ac/Zf0E9i/MdWjfc0kN3NlxHzcTXLdKIpcoVb/VJZkcvOrVlRFf7u66ssk5YA0bXw1qqfito7PaiFunZyglYlt+R/67JH2H1vPjl8=')
  divergence_key: service=wafv2|CreateAPIKey|status=200->200|keys=$.APIKey
  affected (2): wafv2-api-key-lifecycle#task#1, wafv2-delete-apikey-nonexistent-rejected#task#4
  Expected: an APIKey value with the shape the recorded key has (a value copyable verbatim into a JavaScript CAPTCHA integration; the recorded shape is not satisfied by '+', '/' and '=' characters).
  Actual: padded standard-base64 (A-Za-z0-9+/ with '=' padding), 224 characters, produced by crate::state::new_api_key via crate::state::api_key_coder (base64 STANDARD), src/state/api_keys.rs.

Cause 2 — fixture wafv2-api-key-lifecycle, step task#2, operation ListAPIKeys, verdict mismatch, expected_status 200 / actual_status 200:
  $.ApplicationIntegrationURL: resource_not_identified (expected 'https://d1bdd7b0ad06.us-west-2.captcha-sdk.awswaf.com/d1bdd7b0ad06/', got 'https://127.0.0.1:43059/aa730e0b0523/')
  divergence_key: service=wafv2|ListAPIKeys|status=200->200|keys=$.ApplicationIntegrationURL
  affected (3): wafv2-api-key-lifecycle#task#2, wafv2-delete-apikey-nonexistent-rejected#task#1, wafv2-delete-apikey-nonexistent-rejected#task#3
  Expected form: https://<integration-id>.<region>.captcha-sdk.awswaf.com/<integration-id>/ — the recorded id (d1bdd7b0ad06) and region (us-west-2) are the account/endpoint values filling that template, not the requirement; the requirement is that the integration id is the authority's leading label AND the single path segment, with the region label and the captcha-sdk.awswaf.com suffix between them.
  Actual form: https://<announced-authority>/<integration-id>/ — authority is the bare address the request arrived at, with no id label, no region label and no integration domain (crate::state::application_integration_url, src/state/captcha_integration.rs).

No other wafv2 divergence in this replay is net-new: the DescribeAllManagedProducts catalog cluster is already owned by 20261205T082844Z-wafv2-describeallmanagedproducts-catalog-omits-the-marketplace-vendor-managed.md.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from this checkout.
2. Replay trace set simparity-wire-aws-v1.
3. Cause 1: replay fixture wafv2-api-key-lifecycle step task#1 — CreateAPIKey with Scope and one TokenDomain. The call answers 200 and $.APIKey is padded standard base64 containing '+', '/' and a trailing '=', which fails the recorded shape for $.APIKey. The same divergence recurs at wafv2-delete-apikey-nonexistent-rejected#task#4.
4. Cause 2: replay fixture wafv2-api-key-lifecycle step task#2 — ListAPIKeys for the same scope. The call answers 200 and $.ApplicationIntegrationURL is https://<announced-authority>/<integration-id>/ instead of https://<integration-id>.<region>.captcha-sdk.awswaf.com/<integration-id>/: the authority carries no integration-id label, no region label and not the captcha-sdk.awswaf.com suffix. The same divergence recurs at wafv2-delete-apikey-nonexistent-rejected#task#1 and #task#3.
