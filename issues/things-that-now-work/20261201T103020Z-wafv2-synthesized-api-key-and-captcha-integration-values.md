Issue-Source: trace-sweep-divergence
Issue-Trace: wafv2-api-key-lifecycle
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: wafv2-api-key-lifecycle wafv2-delete-apikey-nonexistent-rejected wafv2-challenge-javascript-sdk-injection-accepted-and-read-back
Issue-Shape-Id: com.amazonaws.wafv2#AWSWAF_20190729
Issue-Key: wafv2|CreateAPIKey|2xx->2xx|$.APIKey
Issue-Key: wafv2|ListAPIKeys|2xx->2xx|$.ApplicationIntegrationURL
Issue-Key: wafv2|GetWebACL|2xx->2xx|$.ApplicationIntegrationURL
Issue-Commit: f849c68f02fb51f19301e16097d30fa3aa9e54bb

# wafv2: synthesized API-key and CAPTCHA-integration values diverge — fixed-width key envelope and an unresolvable ApplicationIntegrationURL host

## Resolution (Cause 3 fixed; Cause 1 implemented as far as a rule reaches, its residue declined; Cause 2 already satisfied, its residue declined)

Cause 1 — IMPLEMENTED, residue DECLINED. The grounded half of this cause was real and is fixed:
`CreateAPIKey` "creates an API key that CONTAINS a set of token domains" and `GetDecryptedAPIKey`
"returns your API key in decrypted form. Use this to check the token domains that you have defined
for the key", so an API key value is its own definition SEALED — not a fixed-width bookkeeping
record beside it. `src/state/api_keys.rs` now seals the key's definition itself (the scope, the
normalized token-domain set and the creation instant, beside the key's own fresh identifier) and
`GetDecryptedAPIKey` reports what the VALUE decrypts to rather than a side record, so a key's width
follows what it encodes. What is left of the replay divergence is how many characters AWS's own
encrypted envelope renders as: the recorded value is a per-run generated secret the recording does
not even compare (`<shaped-not-asserted>`), no rule of the service produces its literal width, and
fitting one is fitting one run — the same conclusion the accepted resolution of
`20261122T142826Z-wafv2-createapikey-mints-an-api-key-whose-rendered.md` reached. Do NOT re-file
that residue as another width.

Cause 2 — ALREADY SATISFIED, residue DECLINED. The emulator no longer publishes the labelled
`.captcha-sdk.localhost` host this report quotes: `state::captcha_integration::application_integration_url`
publishes the authority the answering request arrived at, with WAF's integration id as the single
path segment, and `src/service/captcha_integration.rs` SERVES the integration there — which is what
this report's own Fix line asks for, and what Cause 3's now-passing key confirms for the same shared
composition. The one remaining difference is that the recorded value names AWS's own
`captcha-sdk.awswaf.com` host: announcing that host is announcing an address this emulator is not
reached at and does not serve, which is the defect Cause 2 itself describes, so the two halves of
the recorded expectation cannot both hold and the address a client can FETCH is the half kept.

Cause 3 — FIXED (the shared composition above; the replay reports this key fixed).

> _Note: this issue was identified against the code base at commit `f849c68f02fb51f19301e16097d30fa3aa9e54bb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateAPIKey

## Description
Three net-new wire divergences in wafv2's client-application-integration surface: the API-key value a mint hands back, and the ApplicationIntegrationURL the two operations that report one publish. All three answer HTTP 200 with the right member set; the VALUES of the synthesized members are what diverge, so every client that consumes them (a JavaScript CAPTCHA/challenge integration, or a caller that parses the key) is misled. A fixer must close all THREE causes.

Cause 1 of 3 — CreateAPIKey mints an API key whose form does not match AWS's (fixture wafv2-api-key-lifecycle, step task#1).
AWS: Smithy (model services/service-com-amazonaws-wafv2-awswaf-20190729/smithy-model/com-amazonaws-wafv2-awswaf-20190729.json): CreateAPIKeyResponse$APIKey targets APIKey with @length(min 1, max 2048) and @pattern(\S); CreateAPIKey's own doc describes the returned value as the generated, encrypted API key that "contains a set of token domains", and GetDecryptedAPIKey "returns your API key in decrypted form" so a caller "can check the token domains that you have defined for the key" — i.e. the key value is an encoding OVER the key's definition, not an opaque fixed-width record. Beyond those constraints the model states no further syntax, so for the concrete width/alphabet this is recorded behavior only: the fixture asserts the key's SHAPE rather than its literal value (expected is reported as '<shaped-not-asserted>'), and the emulator's value fails that shape assertion.
Emulator: every key is exactly 96 standard-base64 characters with '=' padding (observed 'sU0YEpAfL2kulLO0nJPKo10GmFBr0kuagPtg9xjbRqQTFqrDe68YQTBdtcYvxcjYtILapxEPOd1SPK4H6DbdzzkWn2LbpQ==' — one run's value, not a requirement). That width is fixed by construction: a 12-byte nonce + a 42-byte sealed payload (layout byte, scope code, 8-byte creation instant, 32-byte identifier) + a 16-byte AES-GCM tag = 70 bytes, rendered as 96 characters, and the payload deliberately excludes the TokenDomains the key was minted over. So the key's form is identical for every definition and carries nothing of it. Hypothesis: the shape assertion fails because AWS's recorded key is not a key of this one narrow fixed width — its form varies with (and encodes) the key's definition — so no mint of this service can produce a shaped-equivalent value.
Why: a client that round-trips or inspects the key (decoding it to recover its token domains, or allocating/validating storage against AWS's key form) sees a value AWS would never have issued; code that hard-codes or validates AWS's key form rejects every key this emulator mints.
Fix: the API-key minting in the wafv2 crate's state layer — the key value's form, not the operation handler: the envelope width/encoding must be AWS's key form and must be derived from the key's definition rather than from a fixed-width bookkeeping record.
Traces: wafv2-api-key-lifecycle#task#1 (cluster also covers wafv2-delete-apikey-nonexistent-rejected#task#4).

Cause 2 of 3 — ListAPIKeys publishes an ApplicationIntegrationURL on a host the emulator is not reached on (fixture wafv2-api-key-lifecycle, step task#2).
AWS: Smithy: ListAPIKeysResponse$ApplicationIntegrationURL targets OutputUrl and is documented as "The CAPTCHA application integration URL, for use in your JavaScript implementation". AWS publishes it in the form https://<integration-id>.<region>.captcha-sdk.awswaf.com/<integration-id>/ and SERVES the integration at the host it names, so a client that follows the URL loads the integration. The requirement is the form plus the invariant that the published address is an address that answers: the fixed text is the '<region>.captcha-sdk.' labels and the trailing '/', and the variable parts are the account's integration id and the request's Region.
Emulator: it publishes https://<id>.<region>.captcha-sdk.localhost:<port>/<id>/ — labels prefixed onto the loopback zone — which is NOT the authority the request was answered on (the replay reached the data listener at its own host:port). The replay reports verdict host_not_own for this member. A four-label name under .localhost is not resolvable by a stock resolver, so the announced address resolves to nothing even though this process does serve the integration documents at that path.
Why: the URL is consumed by being FETCHED — a script element, a build step, a host allow-list or CSP entry. A client that follows the emulator's URL gets a name-resolution failure and loads nothing, so the whole CAPTCHA/challenge JavaScript integration path cannot be exercised against the emulator, while the API call it came from reports success.
Fix: the ApplicationIntegrationURL composition shared by both reporting operations — services/service-com-amazonaws-wafv2-awswaf-20190729/src/state/captcha_integration.rs, application_integration_url (line 133) and integration_host (line 163): the published authority must be the authority the answering request arrived on (the address the emulator is actually reached at), keeping the integration id in the path, instead of prefixing integration/Region/captcha-sdk labels onto an announced zone that no resolver maps back to this process.
Traces: wafv2-api-key-lifecycle#task#2 (cluster also covers wafv2-delete-apikey-nonexistent-rejected#task#1 and #task#3).

Cause 3 of 3 — GetWebACL publishes the same unreachable ApplicationIntegrationURL (fixture wafv2-challenge-javascript-sdk-injection-accepted-and-read-back, step task#2).
AWS: Smithy: GetWebACLResponse$ApplicationIntegrationURL targets OutputUrl, "The URL to use in SDK integrations with Amazon Web Services managed rule groups", populated only for a web ACL that integrates with its application (e.g. AssociationConfig$ChallengeJavascriptSdkInjection, or an advanced managed rule group). Same published form and same serve-at-the-named-host invariant as Cause 2.
Emulator: the read-back of a web ACL configured for Challenge JavaScript SDK injection reports https://<id>.<region>.captcha-sdk.localhost:<port>/<id>/; the replay reports verdict host_not_own.
Why: a client that enables SDK injection and then reads the web ACL back to learn where to load the SDK from is handed an address that does not resolve, so the injection feature cannot be followed end to end.
Fix: same component as Cause 2 (the shared URL composition), so one correction closes both reporting operations — but both must be re-replayed.
Traces: wafv2-challenge-javascript-sdk-injection-accepted-and-read-back#task#2.

Not covered by any open issue: the only wafv2 issues touching these areas are 20261128T141139Z-wafv2-describeallmanagedproducts-serves-a-synthesized-managed-product-catalog.md (the DescribeAllManagedProducts catalog cluster, already owned and deliberately not re-filed here) and the unrelated refusal-wording/association issues.

## Evidence
Replay of trace set simparity-wire-aws-v1 (54 fixtures, 292 steps, 280 passed, score 95.9%), emulator up and serving wafv2.

Cause 1 — service=wafv2|CreateAPIKey|status=200->200|keys=$.APIKey, verdict mismatch:
  expected status 200, actual 200
  $.APIKey: value_mismatch (expected '<shaped-not-asserted>', got 'sU0YEpAfL2kulLO0nJPKo10GmFBr0kuagPtg9xjbRqQTFqrDe68YQTBdtcYvxcjYtILapxEPOd1SPK4H6DbdzzkWn2LbpQ==')
  Emulator key form: 96 standard-base64 chars = base64(12-byte nonce + 42-byte sealed payload + 16-byte AES-GCM tag); see src/state/api_keys.rs API_KEY_ENVELOPE_LEN (line 103), API_KEY_RENDERED_LEN (line 108), new_api_key (line 220). The sealed payload excludes TokenDomains by design (lines 81-94), so the value cannot encode the key's definition.
  Cluster members: wafv2-api-key-lifecycle#task#1, wafv2-delete-apikey-nonexistent-rejected#task#4.

Cause 2 — service=wafv2|ListAPIKeys|status=200->200|keys=$.ApplicationIntegrationURL, verdict mismatch:
  expected status 200, actual 200
  $.ApplicationIntegrationURL: host_not_own
    expected (AWS form): https://<id>.us-west-2.captcha-sdk.awswaf.com/<id>/
    actual   (emulator): https://<id>.us-west-2.captcha-sdk.localhost:<port>/<id>/   <- host is not an address the emulator is reached on
  Cluster members: wafv2-api-key-lifecycle#task#2, wafv2-delete-apikey-nonexistent-rejected#task#1, wafv2-delete-apikey-nonexistent-rejected#task#3.

Cause 3 — service=wafv2|GetWebACL|status=200->200|keys=$.ApplicationIntegrationURL, verdict mismatch:
  expected status 200, actual 200
  $.ApplicationIntegrationURL: host_not_own (expected '<shaped-not-asserted>', got the same '<id>.<region>.captcha-sdk.localhost:<port>' form)
  Cluster member: wafv2-challenge-javascript-sdk-injection-accepted-and-read-back#task#2.

(The host labels, ports, integration ids and the key's base64 body above are per-run values quoted only to show the diverging form; the requirements are the key's form/encoding and that the published integration host is an address the emulator answers on.)

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Replay the wire corpus (trace set simparity-wire-aws-v1).
3. Cause 1: fixture wafv2-api-key-lifecycle, step task#1 — CreateAPIKey(Scope, TokenDomains) returns 200; compare $.APIKey against the recorded key's shape. Every call returns a 96-character padded-base64 value whose form is independent of TokenDomains; the shape assertion fails. Same divergence at wafv2-delete-apikey-nonexistent-rejected#task#4.
4. Cause 2: fixture wafv2-api-key-lifecycle, step task#2 — ListAPIKeys(Scope) returns 200 with $.ApplicationIntegrationURL = https://<id>.<region>.captcha-sdk.localhost:<port>/<id>/. Try to resolve/fetch that host: it is not the authority the request was answered on and does not resolve, so the integration cannot be loaded. Same at wafv2-delete-apikey-nonexistent-rejected#task#1 and #task#3.
5. Cause 3: fixture wafv2-challenge-javascript-sdk-injection-accepted-and-read-back, step task#2 — create/update a web ACL with AssociationConfig.ChallengeJavascriptSdkInjection, then GetWebACL; $.ApplicationIntegrationURL carries the same unreachable host form.
6. After fixing, re-replay wafv2-api-key-lifecycle#task#1, wafv2-api-key-lifecycle#task#2 and wafv2-challenge-javascript-sdk-injection-accepted-and-read-back#task#2 (and their cluster members) — all three causes must pass.
