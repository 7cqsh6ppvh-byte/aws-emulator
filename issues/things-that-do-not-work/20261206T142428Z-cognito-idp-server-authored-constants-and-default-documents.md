Issue-Source: trace-sweep-divergence
Issue-Trace: cognito-idp-create-user-pool-client-oauth-flow-values
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cognito-idp-create-user-pool-client-oauth-flow-values cognito-idp-managed-login-branding-crud cognito-idp-managed-login-branding-lifecycle
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp|CreateUserPoolClient|4xx->4xx|$.message
Issue-Key: cognito-idp|DescribeManagedLoginBranding|2xx->2xx|$.ManagedLoginBranding.Assets[*]
Issue-Key: cognito-idp|DescribeManagedLoginBranding|2xx->2xx|$.ManagedLoginBranding.Settings.componentClasses.dropDown.darkMode.match.itemTextColor
Issue-Key: cognito-idp|DescribeManagedLoginBranding|2xx->2xx|$.ManagedLoginBranding.Settings.componentClasses.statusIndicator.darkMode.pending.indicatorColor
Issue-Key: cognito-idp|DescribeManagedLoginBranding|2xx->2xx|$.ManagedLoginBranding.Settings.componentClasses.statusIndicator.lightMode.pending.indicatorColor
Issue-Key: cognito-idp|DescribeManagedLoginBranding|2xx->2xx|$.ManagedLoginBranding.Settings.components.idpButton.standard.darkMode.defaults.borderColor
Issue-Key: cognito-idp|DescribeManagedLoginBranding|2xx->2xx|$.ManagedLoginBranding.Settings.components.idpButton.standard.darkMode.defaults.textColor
Issue-Key: cognito-idp|DescribeManagedLoginBranding|2xx->2xx|$.ManagedLoginBranding.Settings.components.idpButton.standard.lightMode.defaults.borderColor
Issue-Key: cognito-idp|DescribeManagedLoginBranding|2xx->2xx|$.ManagedLoginBranding.Settings.components.idpButton.standard.lightMode.defaults.textColor
Issue-Key: cognito-idp|DescribeManagedLoginBranding|2xx->2xx|$.ManagedLoginBranding.Settings.components.pageFooter.darkMode.background.color
Issue-Key: cognito-idp|DescribeManagedLoginBranding|2xx->2xx|$.ManagedLoginBranding.Settings.components.pageFooter.lightMode.borderColor
Issue-Key: cognito-idp|DescribeManagedLoginBranding|2xx->2xx|$.ManagedLoginBranding.Settings.components.pageHeader.darkMode.background.color
Issue-Key: cognito-idp|DescribeManagedLoginBranding|2xx->2xx|$.ManagedLoginBranding.Settings.components.pageHeader.lightMode.borderColor
Issue-Key: cognito-idp|DescribeManagedLoginBranding|2xx->2xx|$.ManagedLoginBranding.Settings.components.primaryButton.darkMode.disabled.backgroundColor
Issue-Key: cognito-idp|DescribeManagedLoginBranding|2xx->2xx|$.ManagedLoginBranding.Settings.components.primaryButton.darkMode.disabled.borderColor
Issue-Key: cognito-idp|DescribeManagedLoginBranding|2xx->2xx|$.ManagedLoginBranding.Settings.components.primaryButton.lightMode.disabled.backgroundColor
Issue-Key: cognito-idp|DescribeManagedLoginBranding|2xx->2xx|$.ManagedLoginBranding.Settings.components.primaryButton.lightMode.disabled.borderColor
Issue-Key: cognito-idp|DescribeManagedLoginBrandingByClient|2xx->2xx|$.ManagedLoginBranding.Assets[*]
Issue-Key: cognito-idp|DescribeManagedLoginBrandingByClient|2xx->2xx|$.ManagedLoginBranding.Settings.componentClasses.dropDown.darkMode.match.itemTextColor
Issue-Key: cognito-idp|DescribeManagedLoginBrandingByClient|2xx->2xx|$.ManagedLoginBranding.Settings.componentClasses.statusIndicator.darkMode.pending.indicatorColor
Issue-Key: cognito-idp|DescribeManagedLoginBrandingByClient|2xx->2xx|$.ManagedLoginBranding.Settings.componentClasses.statusIndicator.lightMode.pending.indicatorColor
Issue-Key: cognito-idp|DescribeManagedLoginBrandingByClient|2xx->2xx|$.ManagedLoginBranding.Settings.components.idpButton.standard.darkMode.defaults.borderColor
Issue-Key: cognito-idp|DescribeManagedLoginBrandingByClient|2xx->2xx|$.ManagedLoginBranding.Settings.components.idpButton.standard.darkMode.defaults.textColor
Issue-Key: cognito-idp|DescribeManagedLoginBrandingByClient|2xx->2xx|$.ManagedLoginBranding.Settings.components.idpButton.standard.lightMode.defaults.borderColor
Issue-Key: cognito-idp|DescribeManagedLoginBrandingByClient|2xx->2xx|$.ManagedLoginBranding.Settings.components.idpButton.standard.lightMode.defaults.textColor
Issue-Key: cognito-idp|DescribeManagedLoginBrandingByClient|2xx->2xx|$.ManagedLoginBranding.Settings.components.pageFooter.darkMode.background.color
Issue-Key: cognito-idp|DescribeManagedLoginBrandingByClient|2xx->2xx|$.ManagedLoginBranding.Settings.components.pageFooter.lightMode.borderColor
Issue-Key: cognito-idp|DescribeManagedLoginBrandingByClient|2xx->2xx|$.ManagedLoginBranding.Settings.components.pageHeader.darkMode.background.color
Issue-Key: cognito-idp|DescribeManagedLoginBrandingByClient|2xx->2xx|$.ManagedLoginBranding.Settings.components.pageHeader.lightMode.borderColor
Issue-Key: cognito-idp|DescribeManagedLoginBrandingByClient|2xx->2xx|$.ManagedLoginBranding.Settings.components.primaryButton.darkMode.disabled.backgroundColor
Issue-Key: cognito-idp|DescribeManagedLoginBrandingByClient|2xx->2xx|$.ManagedLoginBranding.Settings.components.primaryButton.darkMode.disabled.borderColor
Issue-Key: cognito-idp|DescribeManagedLoginBrandingByClient|2xx->2xx|$.ManagedLoginBranding.Settings.components.primaryButton.lightMode.disabled.backgroundColor
Issue-Key: cognito-idp|DescribeManagedLoginBrandingByClient|2xx->2xx|$.ManagedLoginBranding.Settings.components.primaryButton.lightMode.disabled.borderColor
Issue-Commit: a6b33b3578116a83e3595d86dd7029c962489665

# cognito-idp: server-authored constants and default documents are incomplete on validation and managed-login-branding reads (3 causes)

> _Note: this issue was identified against the code base at commit `a6b33b3578116a83e3595d86dd7029c962489665`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateUserPoolClient, DescribeManagedLoginBranding, DescribeManagedLoginBrandingByClient

## Description
3 net-new root causes in cognito-idp, grounded in wire fixture steps the replay marked neither already-filed nor OWNED (stub_path empty, owned_by empty). The causes are numbered below and ALL THREE must be closed before this issue is submitted as fixed; each carries its own fixture and step. Smithy citations are from services/service-com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice/smithy-model/com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice.json.

=== Cause 1 of 3: the AllowedOAuthFlows validation refusal quotes an enum value set that is missing jwt_bearer. ===
AWS: Smithy CreateUserPoolClient input carries AllowedOAuthFlows (OAuthFlowsType, a list of OAuthFlowType, @length min 0 max 3) and models InvalidParameterException (errorKind client, httpError 400) and InvalidOAuthFlowException (400). An AllowedOAuthFlows entry outside the accepted set is refused HTTP 400 InvalidParameterException with the standard aggregate-validation sentence: "<n> validation error(s) detected: Value '<rejected list>' at 'allowedOAuthFlows' failed to satisfy constraint: Member must satisfy constraint: [Member must satisfy enum value set: [implicit, client_credentials, code, jwt_bearer]]". Fixed text: the "validation error detected", "failed to satisfy constraint: Member must satisfy constraint: [Member must satisfy enum value set: [...]]" scaffolding, the member path 'allowedOAuthFlows' and the bracketed value set itself, which is a server-side CONSTANT and must list all four accepted values in that order. Variable parts: the error count and the quoted rejected value, both taken from the request. Note that the on-disk OAuthFlowType enum lists only [code, implicit, client_credentials]; the recorded AWS refusal enumerates a fourth accepted value, jwt_bearer, so the constant this message must quote comes from the recorded behavior, not from the model enum.
Emulator: same HTTP 400, same code, same member path, but quotes the set as [implicit, client_credentials, code] — jwt_bearer is absent, so the refusal tells the caller a value AWS accepts is not accepted.
Why: a client relying on AWS's behavior reads this sentence to learn the legal set — it is the only machine-readable enumeration on the refusal path, and SDK/console/template-lint error surfaces reproduce it verbatim. Quoting a three-value set both breaks exact-sentence assertions and actively misinforms: a caller is told jwt_bearer is invalid, so a configuration AWS would accept is never attempted.
Fix: the validation constant backing the AllowedOAuthFlows check in the CreateUserPoolClient handler of the cognito-idp service (and the matching UpdateUserPoolClient path) — extend the quoted accepted-value set to [implicit, client_credentials, code, jwt_bearer] in that order and keep the surrounding sentence as AWS words it. Related, does NOT carry this fixture step: open issue 20261130T072656Z-cognito-idp-validation-constants-diverge-wrong-username-grammar.md covers other wrong validation constants (username grammar, challenge-name enum set, branding-id pattern) and the replay reported this cluster unowned.
Traces: cognito-idp-create-user-pool-client-oauth-flow-values#task#2 (representative), and the same refusal at task#3 of that fixture.

=== Cause 2 of 3: DescribeManagedLoginBranding returns a truncated Cognito-provided default branding document — 8 of the default Assets and a set of default Settings colors are missing. ===
AWS: Smithy DescribeManagedLoginBranding returns ManagedLoginBranding (ManagedLoginBrandingType) whose Assets is an AssetListType (@length min 0 max 40) and whose Settings is a Document; UseCognitoProvidedValues is documented as "applies the default branding style options ... managed by Amazon Cognito". When a branding style is created from Cognito-provided values, the read-back document is the COMPLETE default document Cognito manages: the recorded answer carries the full default Assets list (indices 0..37 present, each a base64 Bytes image for a category/colour-mode/extension role) and a Settings document in which every component and component-class leaf that the default defines carries a value. The individual asset bytes and colour literals are server-authored constants of the default document, not per-run values.
Emulator: answers HTTP 200 with a document that stops short — Assets[30] through Assets[37] are absent (only 30 of the 38 default assets are served) and the Settings document omits the default leaves componentClasses.dropDown.darkMode.match.itemTextColor, componentClasses.statusIndicator.darkMode.pending.indicatorColor, componentClasses.statusIndicator.lightMode.pending.indicatorColor, components.idpButton.standard.darkMode.defaults.borderColor, components.idpButton.standard.darkMode.defaults.textColor, components.idpButton.standard.lightMode.defaults.borderColor, components.idpButton.standard.lightMode.defaults.textColor, components.pageFooter.darkMode.background.color, components.pageFooter.lightMode.borderColor, components.pageHeader.darkMode.background.color, components.pageHeader.lightMode.borderColor, components.primaryButton.darkMode.disabled.backgroundColor, components.primaryButton.darkMode.disabled.borderColor, components.primaryButton.lightMode.disabled.backgroundColor and components.primaryButton.lightMode.disabled.borderColor.
Why: a client relying on AWS's behavior uses this read as the starting point for editing a branding style: it loads the default document, mutates leaves and writes it back. With leaves and assets missing, the round trip silently drops them, a branding editor renders with no footer/header background, no disabled-button colours and no pending status indicator, and tooling that iterates the asset list indexes past the end. Any code that validates the document against the 40-asset model bound also sees a document AWS never returns.
Fix: the Cognito-provided default branding document in the cognito-idp managed-login-branding state/seed data, surfaced by the DescribeManagedLoginBranding handler — complete the default Assets list to the full default set and fill in the missing default Settings leaves, so a style created from Cognito-provided values reads back whole.
Traces: cognito-idp-managed-login-branding-crud#task#6.

=== Cause 3 of 3: DescribeManagedLoginBrandingByClient serves the same truncated default branding document on the by-client read path. ===
AWS: Smithy DescribeManagedLoginBrandingByClient resolves the branding style assigned to an app client and returns the same ManagedLoginBrandingType payload as DescribeManagedLoginBranding; the recorded answer carries the identical complete default document (Assets 0..37 and every default Settings leaf).
Emulator: the by-client read answers HTTP 200 with the same truncation — Assets[30]..Assets[37] absent and the same default Settings colour leaves missing — so the defect is reachable from both read paths and must be verified on both after the fix (the by-client path may resolve the document through its own code path rather than sharing the one Cause 2 names).
Why: the by-client read is the one the hosted-UI/managed-login client actually uses to resolve its style, so the incomplete document is what a browser-side integration renders from; a fix applied only to the by-id path leaves the client-facing surface wrong.
Fix: the managed-login-branding resolution behind the DescribeManagedLoginBrandingByClient handler — resolve and serve the same complete default document as the by-id read, ideally through the one shared default document that Cause 2 repairs.
Traces: cognito-idp-managed-login-branding-lifecycle#task#6.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, bootstrap_signal=false, 2695 steps, score 97.8%). All three clusters carry stub_path="" and owned_by=[].

Cause 1 — fixture cognito-idp-create-user-pool-client-oauth-flow-values step task#2, operation CreateUserPoolClient (expected 400, got 400); same divergence at task#3:
  $.message: value_mismatch
    expected: "1 validation error detected: Value '[password]' at 'allowedOAuthFlows' failed to satisfy constraint: Member must satisfy constraint: [Member must satisfy enum value set: [implicit, client_credentials, code, jwt_bearer]]"
    got:      "1 validation error detected: Value '[password]' at 'allowedOAuthFlows' failed to satisfy constraint: Member must satisfy constraint: [Member must satisfy enum value set: [implicit, client_credentials, code]]"
  (the quoted rejected value '[password]' and the error count come from the request; the bracketed accepted set is the constant that diverges — jwt_bearer missing.)
  Smithy: CreateUserPoolClient.AllowedOAuthFlows -> OAuthFlowsType (@length 0..3) of OAuthFlowType, on-disk values [code, implicit, client_credentials]; errors InvalidParameterException(400), InvalidOAuthFlowException(400).

Cause 2 — fixture cognito-idp-managed-login-branding-crud step task#6, operation DescribeManagedLoginBranding (expected 200, got 200). Diverging keys reported by the replay:
  $.ManagedLoginBranding.Assets[30] .. Assets[37]: missing (each expected an asset object with base64 Bytes; got None)
  $.ManagedLoginBranding.Settings.componentClasses.dropDown.darkMode.match.itemTextColor: missing
  $.ManagedLoginBranding.Settings.componentClasses.statusIndicator.darkMode.pending.indicatorColor: missing
  $.ManagedLoginBranding.Settings.componentClasses.statusIndicator.lightMode.pending.indicatorColor: missing
  $.ManagedLoginBranding.Settings.components.idpButton.standard.darkMode.defaults.borderColor / .textColor: missing
  $.ManagedLoginBranding.Settings.components.idpButton.standard.lightMode.defaults.borderColor / .textColor: missing
  $.ManagedLoginBranding.Settings.components.pageFooter.darkMode.background.color: missing
  $.ManagedLoginBranding.Settings.components.pageFooter.lightMode.borderColor: missing
  $.ManagedLoginBranding.Settings.components.pageHeader.darkMode.background.color: missing
  $.ManagedLoginBranding.Settings.components.pageHeader.lightMode.borderColor: missing
  $.ManagedLoginBranding.Settings.components.primaryButton.darkMode.disabled.backgroundColor / .borderColor: missing
  $.ManagedLoginBranding.Settings.components.primaryButton.lightMode.disabled.backgroundColor / .borderColor: missing
  Smithy: ManagedLoginBrandingType{Assets: AssetListType @length 0..40, Settings: Document, UseCognitoProvidedValues: boolean default false}.

Cause 3 — fixture cognito-idp-managed-login-branding-lifecycle step task#6, operation DescribeManagedLoginBrandingByClient (expected 200, got 200): the identical set of missing Assets[30]..Assets[37] and the identical missing Settings leaves, reached through the by-client read path.

Branding ids, pool ids and timestamps in these fixtures are per-run values and are not part of the requirement; the asset bytes and colour literals of the Cognito-provided DEFAULT document are server-authored constants and are.

## Steps to Reproduce
0. Clone this checkout, boot the emulator from it and replay wire trace set simparity-wire-aws-v1; the three fixture steps in the Traces lines fail as shown. Re-replay all three together after fixing.
1. Cause 1 (cognito-idp-create-user-pool-client-oauth-flow-values#task#2, and task#3): CreateUserPool, then CreateUserPoolClient with AllowedOAuthFlows=['password'] (a value outside the accepted set) and AllowedOAuthFlowsUserPoolClient=true. Expected HTTP 400 InvalidParameterException whose message quotes the accepted set as [implicit, client_credentials, code, jwt_bearer]; observed the same sentence with jwt_bearer omitted. Control that must keep working: AllowedOAuthFlows=['code'] / ['implicit'] / ['client_credentials'] are still accepted, and a request naming jwt_bearer must NOT be refused by the enum check.
2. Cause 2 (cognito-idp-managed-login-branding-crud#task#6): CreateManagedLoginBranding for a pool/app client with UseCognitoProvidedValues=true (Settings and Assets omitted), then DescribeManagedLoginBranding(UserPoolId, ManagedLoginBrandingId, ReturnMergedResources=true). Expected HTTP 200 whose ManagedLoginBranding.Assets carries the complete default list (indices 0..37, each with Bytes) and whose Settings document carries every default leaf, including componentClasses.statusIndicator.{darkMode,lightMode}.pending.indicatorColor, componentClasses.dropDown.darkMode.match.itemTextColor, components.idpButton.standard.{darkMode,lightMode}.defaults.{borderColor,textColor}, components.pageHeader/.pageFooter background and border colours and components.primaryButton.{darkMode,lightMode}.disabled.{backgroundColor,borderColor}. Observed only Assets[0..29] and those Settings leaves absent.
3. Cause 3 (cognito-idp-managed-login-branding-lifecycle#task#6): same setup, but read the style with DescribeManagedLoginBrandingByClient(UserPoolId, ClientId, ReturnMergedResources=true). Expected the identical complete default document; observed the identical truncation. Verify BOTH read paths after the fix — the by-client path resolves the document separately.
