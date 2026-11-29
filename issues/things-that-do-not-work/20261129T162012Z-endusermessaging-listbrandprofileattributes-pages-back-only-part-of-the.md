Issue-Source: trace-sweep-divergence
Issue-Trace: endusermessaging-brand-profile-lifecycle
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: endusermessaging-brand-profile-lifecycle
Issue-Shape-Id: com.amazonaws.endusermessaging#EndUserMessaging
Issue-Key: endusermessaging|ListBrandProfileAttributes|2xx->2xx|$.brandProfileAttributes[*]
Issue-Commit: 7daa1952af02a52d37a8f5d3548632d01db36f56

# endusermessaging ListBrandProfileAttributes pages back only part of the default attribute template

> _Note: this issue was identified against the code base at commit `7daa1952af02a52d37a8f5d3548632d01db36f56`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListBrandProfileAttributes

## Description
1 net-new cause. The open issue 20261117T042000Z-endusermessaging-createbrandprofile-attributescreated-undercounts-the-service-default-attribute.md describes the CREATE-side count of the same underlying seed (attributesCreated) and carries only that cluster's replay key; the replay report marks this ListBrandProfileAttributes cluster neither owned nor stub-blocked, so the LIST-side projection of the seed is filed here and named against that issue rather than described as unrelated.

Cause 1 of 1: ListBrandProfileAttributes returns only the first part of the default attribute template a freshly created brand profile holds, so the list a caller pages back is short by most of its entries.
AWS: Smithy (com.amazonaws.endusermessaging#EndUserMessaging, restJson1): ListBrandProfileAttributes GET /v1/brand-profiles/{brandProfileId}/attributes -> 200, documented "Retrieves a paginated list of the attributes for a brand profile."; output member brandProfileAttributes targets BrandProfileAttributeSummaryList, is @required and @length(min 0, max 100), and the operation is @paginated (inputToken/outputToken nextToken, pageSize maxResults, items brandProfileAttributes). The model does not enumerate the default template itself, so for its contents: recorded behavior only - a profile created with CreateBrandProfile (whose attributesCreated is "The number of default attributes that were created for the brand profile") is seeded with the service's default attribute template, and ListBrandProfileAttributes pages exactly that template back, each entry carrying attributeName, attributeType and category (createdAt/updatedAt are shaped but not asserted). In the recording the template is 25 entries reported in attributeName sort order; beyond the seven the emulator does know it continues with 'Contact First Name' (TEXT / BUSINESS_CONTACT), 'Contact Last Name' (TEXT / BUSINESS_CONTACT), 'Contact Phone' (TEXT / BUSINESS_CONTACT), 'Country' (TEXT / BUSINESS_ADDRESS), 'DBA Name' (TEXT / BUSINESS_IDENTITY), 'Monthly Message Volume' (TEXT / MESSAGING_USE_CASE), 'Opt-In Description' (TEXT / OPT_IN_CONSENT), 'Opt-In Type' (TEXT / OPT_IN_CONSENT), 'Postal Code' (TEXT / BUSINESS_ADDRESS) and further slots through index 24. The requirement is that the list report every default attribute the create seeded - the service's real template, with each slot's own name, type and category - not any one recording's literal count.
Emulator: 200 with a brandProfileAttributes list of only 7 entries (indices 0..6: 'Address Line 2', 'Business Type', 'Business Vertical', 'City', 'Company Address', 'Company Name', 'Contact Email'), and nextToken absent, so paging to exhaustion still yields 7. Entries 7..24 of the recorded answer are simply missing. The list is faithful to the emulator's own seed: DEFAULT_BRAND_PROFILE_ATTRIBUTES is declared PARTIAL and holds exactly those seven slots, and default_brand_profile_attributes() builds the profile's attribute map from it, so the list is short because the template is short, not because paging is wrong.
Why: brandProfileAttributes is a @required member and this operation is the only way to discover which default attributes a profile holds. A client that enumerates the profile's attributes to render a brand-registration form, to decide which default slots still need values, or to address one by attributeName with GetBrandProfileAttribute / UpdateBrandProfileAttribute / DeleteBrandProfileAttribute sees 18 of the service's default attributes as nonexistent: an update or get against any of them answers ResourceNotFoundException (404) on the emulator where AWS serves the slot, so the whole default-attribute workflow completes successfully against a profile that is missing most of its content. The short list also contradicts the create response's attributesCreated for the same profile.
Fix: the brand-profile default-attribute seed in this service's state (DEFAULT_BRAND_PROFILE_ATTRIBUTES / default_brand_profile_attributes in src/state/brand_profile_attributes.rs, installed by the CreateBrandProfile handler) must carry the service's complete default attribute template - each slot's real attributeName, attributeType and category - so the ListBrandProfileAttributes handler, which already projects and sorts whatever the template installs, reports the full set by construction; no change belongs in the list projection or its paging.
Traces: endusermessaging-brand-profile-lifecycle#task#4 (the only affected step in this cluster).

## Evidence
Replayed against the emulator built from this checkout. Cluster endusermessaging-brand-profile-lifecycle#task#4, ListBrandProfileAttributes, expected 200 / actual 200 (1 affected step):
  $.brandProfileAttributes[7]: missing (expected {'attributeName': 'Contact First Name', 'attributeType': 'TEXT', 'category': 'BUSINESS_CONTACT', 'createdAt': '<shaped-not-asserted>', 'updatedAt': '<shaped-not-asserted>'}, got None)
  $.brandProfileAttributes[8]: missing (expected {'attributeName': 'Contact Last Name', 'attributeType': 'TEXT', 'category': 'BUSINESS_CONTACT', ...}, got None)
  $.brandProfileAttributes[9]: missing (expected {'attributeName': 'Contact Phone', 'attributeType': 'TEXT', 'category': 'BUSINESS_CONTACT', ...}, got None)
  $.brandProfileAttributes[10]: missing (expected {'attributeName': 'Country', 'attributeType': 'TEXT', 'category': 'BUSINESS_ADDRESS', ...}, got None)
  $.brandProfileAttributes[11]: missing (expected {'attributeName': 'DBA Name', 'attributeType': 'TEXT', 'category': 'BUSINESS_IDENTITY', ...}, got None)
  $.brandProfileAttributes[12]: missing (expected {'attributeName': 'Monthly Message Volume', 'attributeType': 'TEXT', 'category': 'MESSAGING_USE_CASE', ...}, got None)
  $.brandProfileAttributes[13]: missing (expected {'attributeName': 'Opt-In Description', 'attributeType': 'TEXT', 'category': 'OPT_IN_CONSENT', ...}, got None)
  $.brandProfileAttributes[14]: missing (expected {'attributeName': 'Opt-In Type', 'attributeType': 'TEXT', 'category': 'OPT_IN_CONSENT', ...}, got None)
  $.brandProfileAttributes[15]: missing (expected {'attributeName': 'Postal Code', 'attributeType': 'TEXT', 'category': 'BUSINESS_ADDRESS', ...}, got None)
  ... the same 'missing' verdict for every index through $.brandProfileAttributes[24] (divergence_key keys list indices 7..24, i.e. 18 missing entries).

  expected: the list pages back every default attribute the create seeded - the service's default template, each entry with its own attributeName, attributeType and category (25 entries in the recording, in attributeName sort order).
  actual:   7 entries only (indices 0..6), no nextToken, so the remaining 18 default attributes of the profile are unreachable by any operation.

Status and shape otherwise agree: 200, correct member names, and the seven entries that are present match. The same checkout's CreateBrandProfile reports attributesCreated = 7 against a recorded 25 (cluster endusermessaging-brand-profile-deletion-protection#task#1), which is the create-side face of the same short template and is owned by the issue named in the description. createdAt/updatedAt in these entries are per-run values and are not part of this requirement; the counts 25 and 7 are the recorded template size and the emulator's template size, not per-run values.

## Steps to Reproduce
1. POST /v1/brand-profiles with {"brandProfileName": "<any name matching ^[A-Za-z0-9_ -]*[A-Za-z0-9_-][A-Za-z0-9_ -]*$"} (CreateBrandProfile) and keep the returned brandProfileId.
2. GET /v1/brand-profiles/{brandProfileId}/attributes (ListBrandProfileAttributes), following nextToken to exhaustion.
3. Count brandProfileAttributes and compare the attributeName set with the create's attributesCreated: the emulator returns 7 entries ('Address Line 2', 'Business Type', 'Business Vertical', 'City', 'Company Address', 'Company Name', 'Contact Email'); AWS returns the service's full default template (25 entries in the recording, continuing with 'Contact First Name', 'Contact Last Name', 'Contact Phone', 'Country', 'DBA Name', 'Monthly Message Volume', 'Opt-In Description', 'Opt-In Type', 'Postal Code', ...).
4. GET /v1/brand-profiles/{brandProfileId}/attributes/Country (GetBrandProfileAttribute) - a default slot AWS seeds: the emulator answers ResourceNotFoundException (404) because the slot was never installed.
Replay: fixture endusermessaging-brand-profile-lifecycle step task#4.
