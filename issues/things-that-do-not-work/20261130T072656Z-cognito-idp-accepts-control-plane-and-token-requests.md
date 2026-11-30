Issue-Source: trace-sweep-divergence
Issue-Trace: cognito-idp-create-user-pool-username-and-alias-attributes-together-rejected
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cognito-idp-create-user-pool-username-and-alias-attributes-together-rejected cognito-idp-required-custom-attribute-silently-not-required custom-attribute-schema-max-length-above-2048 identity-provider-identifier-reused-across-providers user-pool-client-unknown-supported-identity-provider cognito-idp-client-token-after-resource-server-deleted cognito-idp-set-user-settings-after-user-pool-deleted reset-required-user-token-refused-for-attribute-verification
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp|CreateUserPool|4xx->2xx|$.__type
Issue-Key: cognito-idp|CreateUserPool|4xx->2xx|$.message
Issue-Key: cognito-idp|CreateUserPool|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: cognito-idp|CreateUserPool|4xx->2xx|status
Issue-Key: cognito-idp|AddCustomAttributes|4xx->2xx|$
Issue-Key: cognito-idp|AddCustomAttributes|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: cognito-idp|AddCustomAttributes|4xx->2xx|status
Issue-Key: cognito-idp|CreateIdentityProvider|4xx->2xx|$.__type
Issue-Key: cognito-idp|CreateIdentityProvider|4xx->2xx|$.message
Issue-Key: cognito-idp|CreateIdentityProvider|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: cognito-idp|CreateIdentityProvider|4xx->2xx|status
Issue-Key: cognito-idp|CreateUserPoolClient|4xx->2xx|$.__type
Issue-Key: cognito-idp|CreateUserPoolClient|4xx->2xx|$.message
Issue-Key: cognito-idp|CreateUserPoolClient|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: cognito-idp|CreateUserPoolClient|4xx->2xx|status
Issue-Key: cognito-idp|ListUserPoolClients|2xx->2xx|$.UserPoolClients[*]
Issue-Key: cognito-idp|GetClientToken|4xx->2xx|$.__type
Issue-Key: cognito-idp|GetClientToken|4xx->2xx|$.message
Issue-Key: cognito-idp|GetClientToken|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: cognito-idp|GetClientToken|4xx->2xx|status
Issue-Key: cognito-idp|SetUserSettings|4xx->2xx|$
Issue-Key: cognito-idp|SetUserSettings|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: cognito-idp|SetUserSettings|4xx->2xx|status
Issue-Commit: ea897784f02eb69bf7d54f9423044516cc9cafdb

# cognito-idp accepts control-plane and token requests AWS refuses, so refused state is created

> _Note: this issue was identified against the code base at commit `ea897784f02eb69bf7d54f9423044516cc9cafdb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateUserPool

## Description
This bundle carries 7 CAUSES. In each, the emulator answers 200 for a request AWS refuses with HTTP 400, so an object AWS never creates enters the emulator's state (or a setting AWS never applies is reported as applied).

Cause 1 of 7: CreateUserPool accepts AliasAttributes and UsernameAttributes together.
AWS: recorded behavior only (the model constrains neither member against the other). AWS answers HTTP 400, __type InvalidParameterException, message 'Only one of the aliasAttributes or usernameAttributes can be set in a User pool.' - entirely fixed text, no variable part. The AWS documentation states the two are mutually exclusive for a pool.
Emulator: HTTP 200 with a created UserPool; the response body carries no __type, no message and no x-amzn-errortype header.
Why: a client that relies on the refusal to catch a contradictory pool definition gets a pool whose sign-in behaviour is undefined (two incompatible username resolutions configured at once), and the contradiction surfaces later as unexplained authentication failures rather than at create time.
Fix: CreateUserPool's request validation - add the mutual-exclusion check before the pool is written to state.
Traces: cognito-idp-create-user-pool-username-and-alias-attributes-together-rejected#task#1 (also cognito-idp-required-custom-attribute-silently-not-required#task#1, custom-attribute-schema-max-length-above-2048#task#1).

Cause 2 of 7: AddCustomAttributes accepts a custom attribute marked Required.
AWS: Smithy: AddCustomAttributes.CustomAttributes -> CustomAttributesListType @length 1..25 of SchemaAttributeType (which has a Required member); error InvalidParameterException (HTTP 400). AWS answers 400 with message 'Required custom attributes are not supported currently.' - entirely fixed text.
Emulator: HTTP 200 with an EMPTY body; the attribute is added and its Required flag is silently dropped.
Why: the caller believes it has added a required attribute, and every subsequent SignUp/AdminCreateUser that omits it succeeds where AWS would have refused the attribute definition outright - the pool's contract silently differs from what the caller asked for.
Fix: AddCustomAttributes' validation - refuse any CustomAttributes entry with Required=true before mutating the pool schema.
Traces: cognito-idp-required-custom-attribute-silently-not-required#task#3.

Cause 3 of 7: CreateIdentityProvider accepts an IdpIdentifier already bound to another provider.
AWS: Smithy: CreateIdentityProvider.IdpIdentifiers -> IdpIdentifiersListType @length 0..50; modeled errors include InvalidParameterException (400) and DuplicateProviderException (400). AWS answers 400 InvalidParameterException with the message 'IdP Identifier <identifier> is already associated with a different identity provider <providerName>' - fixed text 'IdP Identifier ' and ' is already associated with a different identity provider ', with the identifier taken from the request and the owning provider's name read from the pool's state.
Emulator: HTTP 200; the identifier is bound to a second provider, so one identifier now resolves to two providers.
Why: hosted-UI and SAML/OIDC sign-in route by IdP identifier; a duplicate binding makes that routing ambiguous, and the caller is never told its identifier was already taken.
Fix: CreateIdentityProvider's validation/state - check the pool's identifier index before inserting the provider.
Traces: identity-provider-identifier-reused-across-providers#task#3.

Cause 4 of 7: CreateUserPoolClient accepts a SupportedIdentityProviders entry that does not exist in the pool.
AWS: Smithy: CreateUserPoolClient.SupportedIdentityProviders -> SupportedIdentityProvidersListType; modeled errors include InvalidParameterException (400). AWS answers 400 InvalidParameterException 'The provider <providerName> does not exist for User Pool <userPoolId>.' - fixed text 'The provider ', ' does not exist for User Pool ' and the trailing period; variable: the provider name from the request and the pool id from the request.
Emulator: HTTP 200 and a created app client referencing a provider that is not configured.
Why: the client is created in a state AWS forbids; sign-in through the dangling provider fails at runtime with no indication that the misconfiguration was accepted at create time.
Fix: CreateUserPoolClient's validation - resolve every SupportedIdentityProviders entry against the pool's providers (including the built-in COGNITO) before creating the client.
Traces: user-pool-client-unknown-supported-identity-provider#task#2.

Cause 5 of 7: ListUserPoolClients then reports the client AWS never created.
AWS: recorded behavior only. Because Cause 4's CreateUserPoolClient is refused, the subsequent ListUserPoolClients answers 200 with an EMPTY UserPoolClients list.
Emulator: HTTP 200 with UserPoolClients[0] present, carrying the ClientId, UserPoolId and ClientName of the client that should not exist.
Why: the state divergence from Cause 4 is observable on a read path, so a client enumerating app clients sees a phantom client; this is listed as its own cause because closing Cause 4 must also clear the list projection.
Fix: CreateUserPoolClient's state write (the list projection follows from it).
Traces: user-pool-client-unknown-supported-identity-provider#task#3.

Cause 6 of 7: GetClientToken issues a token for scopes whose resource server has been deleted.
AWS: recorded behavior only. Once the resource server that declared a scope is deleted, AWS refuses the client-credentials grant with HTTP 400, __type NotAuthorizedException, message 'Invalid scopes requested' - entirely fixed text, no variable part.
Emulator: HTTP 200 with a token; no __type, no message, no x-amzn-errortype header.
Why: the emulator mints a machine-to-machine access token bearing scopes that no longer exist, so an authorization test that expects the grant to stop working after the resource server is removed passes incorrectly - a security-relevant false negative.
Fix: GetClientToken's handler - re-resolve each requested scope against the live resource-server state before issuing, and refuse with NotAuthorizedException when any is unresolvable.
Traces: cognito-idp-client-token-after-resource-server-deleted#task#8.

Cause 7 of 7: SetUserSettings accepts an MFA setting change while the pool's MFA is off.
AWS: Smithy: SetUserSettings has modeled InvalidParameterException (400). AWS answers 400 InvalidParameterException 'Cannot change the MFA setting when the user pool MFA is off.' - entirely fixed text.
Emulator: HTTP 200 with an EMPTY body and no x-amzn-errortype header; the MFAOptions are recorded.
Why: the caller believes per-user MFA was configured on a pool where MFA is disabled, so the setting has no effect at sign-in and the discrepancy is invisible until authentication behaves unexpectedly.
Fix: SetUserSettings' handler - gate the MFAOptions write on the pool's MfaConfiguration being ON or OPTIONAL.
Traces: cognito-idp-set-user-settings-after-user-pool-deleted#task#6 (also reset-required-user-token-refused-for-attribute-verification#task#7, #task#15).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout. Each cause is a status divergence 400 -> 200 with the error body absent (or, for Cause 5, an 'extra' entry on the read path).

Cause 1 (representative, cognito-idp-create-user-pool-username-and-alias-attributes-together-rejected#task#1):
  status expected 400, got 200
  $.__type expected 'InvalidParameterException', got None
  $.message expected 'Only one of the aliasAttributes or usernameAttributes can be set in a User pool.', got None
  $headers.x-amzn-errortype expected present, got None

Cause 2 (cognito-idp-required-custom-attribute-silently-not-required#task#3): status expected 400, got 200; expected body {'__type': 'InvalidParameterException', 'message': 'Required custom attributes are not supported currently.'}, got {}.
Cause 3 (identity-provider-identifier-reused-across-providers#task#3): status expected 400, got 200; expected message 'IdP Identifier corp.example.com is already associated with a different identity provider sim2real-idpa-8e670337'.
Cause 4 (user-pool-client-unknown-supported-identity-provider#task#2): status expected 400, got 200; expected message 'The provider NoSuchProvider does not exist for User Pool us-west-2_0b3effd7c.'
Cause 5 (user-pool-client-unknown-supported-identity-provider#task#3): $.UserPoolClients[0] extra - expected None, got {'ClientId': ..., 'UserPoolId': ..., 'ClientName': ...}.
Cause 6 (cognito-idp-client-token-after-resource-server-deleted#task#8): status expected 400, got 200; expected __type 'NotAuthorizedException', message 'Invalid scopes requested'.
Cause 7 (cognito-idp-set-user-settings-after-user-pool-deleted#task#6): status expected 400, got 200; expected body {'__type': 'InvalidParameterException', 'message': 'Cannot change the MFA setting when the user pool MFA is off.'}, got {}.

The recorded identifiers above (pool ids, provider names, client ids) are the fixture's values filling AWS's message templates; the templates and their fixed text are the requirement.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Cause 1: replay cognito-idp-create-user-pool-username-and-alias-attributes-together-rejected step task#1 - CreateUserPool with both AliasAttributes and UsernameAttributes set; expect 400 InvalidParameterException.
3. Cause 2: replay cognito-idp-required-custom-attribute-silently-not-required step task#3 - AddCustomAttributes with a SchemaAttributeType carrying Required=true.
4. Causes 3: replay identity-provider-identifier-reused-across-providers step task#3 - CreateIdentityProvider reusing an IdpIdentifier already bound to another provider.
5. Causes 4 and 5: replay user-pool-client-unknown-supported-identity-provider steps task#2 then task#3 - CreateUserPoolClient naming a non-existent SupportedIdentityProviders entry, then ListUserPoolClients.
6. Cause 6: replay cognito-idp-client-token-after-resource-server-deleted step task#8 - GetClientToken after DeleteResourceServer.
7. Cause 7: replay cognito-idp-set-user-settings-after-user-pool-deleted step task#6 - SetUserSettings with MFAOptions on a pool whose MFA is off.
