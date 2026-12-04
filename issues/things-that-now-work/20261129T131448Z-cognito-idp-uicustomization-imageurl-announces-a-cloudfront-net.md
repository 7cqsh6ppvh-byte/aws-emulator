Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp.ui-customization-image-blob-byte-identical-round-trip cognito-idp.ui-customization-image-blob-preserved
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp.ui-customization-image-blob-byte-identical-round-trip|_poll_fetch_bytes#15|PublishedUrlRejected|_url, _route = ctx.endpoint_route(url)
Issue-Key: cognito-idp.ui-customization-image-blob-preserved|_fetch_url_bytes#17|PublishedUrlRejected|_url, _route = ctx.endpoint_route(url)
Issue-Commit: 8ea6d8ca073d8b9252ad906571ca75adfa1d0548

# cognito-idp: UICustomization ImageUrl announces a cloudfront.net host the emulator does not serve, so the hosted logo is unfetchable

> _Note: this issue was identified against the code base at commit `8ea6d8ca073d8b9252ad906571ca75adfa1d0548`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SetUICustomization

## Description
One net-new root cause, grounded in two failing behavioral checks.

Cause 1 of 1: SetUICustomization / GetUICustomization return a UICustomization.ImageUrl pointing at a fabricated AWS CloudFront hostname instead of at an address of the emulator itself, so the uploaded ImageFile blob can never be fetched back.

AWS: Smithy (com.amazonaws.cognitoidentityprovider) SetUICustomization takes ImageFile (blob, @length 0..131072) and returns the required UICustomizationType; GetUICustomization returns the same shape. UICustomizationType.ImageUrl is documented as "A URL path to the hosted logo image of your UI customization." On real AWS that URL resolves and a GET on it returns exactly the bytes that were uploaded in ImageFile (both checks fetch the URL and compare bytes/sha256 against the upload). The model says nothing about the host; the contract the recordings exercise is that ImageUrl is a live, fetchable location serving the uploaded blob byte-for-byte. For an emulator the only hosts that can satisfy that are the emulator's own published hosts.

Emulator: the response's ImageUrl is synthesized as https://<random-hex>.cloudfront.net/<user-pool-id>/<client-id-or-ALL>/assets/login_logo.png — a host that is not one of the emulator's own hosts and that it does not serve. The replay harness refuses the value before any fetch is attempted:
  simparity.published.PublishedUrlRejected: endpoint_url was given https://<hex>.cloudfront.net/<poolId>/<ALL|clientId>/assets/login_logo.png (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener
The fixed part of that divergence is the shape of the announced URL (scheme + an AWS CDN host outside the emulator); the hex label, pool id, client id and port are per-run values. Both GetUICustomization reads agree with SetUICustomization and are stable, and the CSS round-trips, so only the ImageUrl host/route and the absence of a listener serving the blob diverge.

Why: a client that uploads a hosted-UI logo and then renders or validates it follows ImageUrl. Against the emulator that fetch leaves the emulator entirely and hits a non-existent CloudFront distribution: DNS/egress failure, or in a sealed environment a hang, where AWS returns 200 with the uploaded PNG. Any flow that proves the asset was stored (hosted-UI login page assets, branding round-trip assertions, byte-identity checks) cannot pass, and the uploaded ImageFile blob is effectively write-only.

Fix: the SetUICustomization/GetUICustomization handler and serializer in the cognito-idp service crate must build ImageUrl from the emulator's own published endpoint (its own host/port, or a per-resource listener) rather than a fabricated cloudfront.net name, and the emulator must stand up a route under that host that returns the stored ImageFile bytes unmodified (same bytes, stable URL across repeated GetUICustomization calls). The blob itself must be retained in the UI-customization state keyed by (UserPoolId, ClientId incl. the "ALL" default) so the route can serve it.

Traces: cognito-idp.ui-customization-image-blob-byte-identical-round-trip (ImageFile uploaded for ClientId=ALL on a prefix-domain pool), cognito-idp.ui-customization-image-blob-preserved (ImageFile uploaded for a specific app client). Both fail at the same point: the ImageUrl the emulator published is not an address the emulator serves.

## Evidence
Check cognito-idp.ui-customization-image-blob-byte-identical-round-trip [mismatch]
Expected (AWS): SetUICustomization returns UICustomization.ImageUrl; GetUICustomization echoes it; GET ImageUrl -> 200 with bytes identical to the uploaded 67-byte PNG.
Actual (emulator): ImageUrl = https://dedaae33b95fc4.cloudfront.net/us-west-2_9e4360ef7/ALL/assets/login_logo.png
  simparity.published.PublishedUrlRejected: endpoint_url was given https://dedaae33b95fc4.cloudfront.net/us-west-2_9e4360ef7/ALL/assets/login_logo.png (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:36163/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener
  (raised at context.py line 708 endpoint_route -> line 724 _published_target)

Check cognito-idp.ui-customization-image-blob-preserved [mismatch]
Expected (AWS): CSS preserved, ImageUrl stable across two GetUICustomization calls, and sha256(GET ImageUrl) == sha256(uploaded ImageFile).
Actual (emulator): ImageUrl = https://deeb12b9c94024.cloudfront.net/us-west-2_748ef7387/51820352fb78469cb09ddb66a3/assets/login_logo.png
  same PublishedUrlRejected refusal: "its host is not one of the emulator's own hosts" (emulator reached on 127.0.0.1:41147 in that run).

The hex CDN label, pool id, client id and listener port are per-run values; the defect is that the published host is an AWS CDN name rather than an address of the emulator, and no emulator route serves the stored blob.

## Steps to Reproduce
1. CreateUserPool, then CreateUserPoolDomain with a prefix domain and wait for DescribeUserPoolDomain -> DomainDescription.Status == ACTIVE.
2. Call SetUICustomization(UserPoolId=<pool>, ClientId="ALL" (or a real app-client id), CSS=".label-customizable { color: #123456; }", ImageFile=<bytes of a small PNG>).
3. Read UICustomization.ImageUrl from the response (and from GetUICustomization — it matches).
4. Observe the host of ImageUrl is <random-hex>.cloudfront.net, not the host/port the emulator is reached on.
5. HTTP GET that ImageUrl: it does not resolve to the emulator, so the uploaded PNG bytes can never be fetched, where AWS returns the uploaded bytes byte-for-byte.
