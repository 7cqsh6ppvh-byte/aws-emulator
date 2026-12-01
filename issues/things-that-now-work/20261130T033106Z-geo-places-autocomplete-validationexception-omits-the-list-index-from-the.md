Issue-Source: trace-sweep-divergence
Issue-Trace: autocomplete-validation-rejected
Issue-Step: task#5
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: autocomplete-validation-rejected
Issue-Shape-Id: com.amazonaws.geoplaces#PlacesService
Issue-Key: geo-places|Autocomplete|4xx->4xx|$.fieldList[*]
Issue-Key: geo-places|Autocomplete|4xx->4xx|$.message
Issue-Commit: 39097bd98d70c068eb67be50eb957cfd497e3809

# Autocomplete ValidationException omits the list index from the AdditionalFeatures field path

> _Note: this issue was identified against the code base at commit `39097bd98d70c068eb67be50eb957cfd497e3809`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Autocomplete

## Description
Cause 1 of 1: when an element of the Autocomplete `AdditionalFeatures` list is not a member of the `AutocompleteAdditionalFeature` enum, the emulator names the enclosing member (`AdditionalFeatures`) in both the top-level `message` and the `fieldList[].name` instead of naming the offending list ELEMENT by its indexed path (`AdditionalFeatures[0]`).

AWS: Smithy model services/service-com-amazonaws-geoplaces-placesservice — `Autocomplete.AdditionalFeatures` targets `AutocompleteAdditionalFeatureList` (list, @length min 1 max 1, @uniqueItems) whose member is the enum `AutocompleteAdditionalFeature` (values: `Core`). A constraint violation on a list member is reported through the modeled `ValidationException` (httpError 400) whose `FieldList`/`ValidationExceptionField` carries `name` (the name of the offending input element) and `message`. The recording shows AWS reporting the element path, HTTP 400, error `ValidationException`, with message text `'AdditionalFeatures[0]' must contain an enumerated value from AutocompleteAdditionalFeature` and `fieldList[0] = {"name": "AdditionalFeatures[0]", "message": "'AdditionalFeatures[0]' must contain an enumerated value from AutocompleteAdditionalFeature"}`. In that message the fixed text is `'<field-path>' must contain an enumerated value from <EnumShapeName>`; the variable parts are the field path, which for a list member is the member name followed by the zero-based index of the failing element in the request (`AdditionalFeatures[0]`, `AdditionalFeatures[3]`, ... — taken from the request, never a constant), and the enum shape name from the model. The same path string appears in `fieldList[].name` and inside that entry's `message`.

Emulator: returns the correct HTTP 400 and the correct `ValidationException` shape, but with message `'AdditionalFeatures' must contain an enumerated value from AutocompleteAdditionalFeature` and `fieldList[0] = {"name": "AdditionalFeatures", "message": "'AdditionalFeatures' must contain an enumerated value from AutocompleteAdditionalFeature"}` — the `[<index>]` suffix identifying which element failed is absent. Hypothesis: the validator walks the input member-by-member and formats the field path from the member name only, with no index frame pushed when it descends into a list's elements.

Why: a client that parses `fieldList[].name` to attribute the failure back to a specific request element (highlighting the bad entry in a UI, retrying with that element removed, or asserting on the path in a test) cannot tell WHICH list element AWS rejected, and any exact-match assertion on the message or on `fieldList[].name` fails against the emulator while passing against AWS. Because `name` is modeled as required and is the only machine-readable pointer to the offending input, the loss is not cosmetic.

Fix: the Autocomplete input validation / ValidationException construction for the geo-places service — the field-path formatter used when validating members of list shapes must append the failing element's zero-based index (`<member>[<i>]`) and use that same path for both `fieldList[].name` and the interpolated `message` (top-level and per-field). The same formatter is shared by other list-typed inputs in this service, so fixing it at the path-building level rather than special-casing `AdditionalFeatures` is preferred.

Traces: fixture `autocomplete-validation-rejected` step `task#5` (Autocomplete, expected 400 / actual 400, diverging `$.message` and `$.fieldList[0]`).

Note: the open issue 20261127T092722Z-geo-places-autocomplete-and-suggest-success-responses-drop-highlights-and.md covers the Autocomplete/Suggest SUCCESS responses (missing Highlights, wrong PricingBucket) and does not cover this validation-error field path; 20261124T125728Z-geo-places-reversegeocode-returns-the-default-view-placeid-when-politicalview.md is unrelated.

## Evidence
Replay of fixture `autocomplete-validation-rejected`, step `task#5` (service geo-places, operation Autocomplete), verdict mismatch, expected status 400 / actual status 400:

$.message: value_mismatch
  expected: "'AdditionalFeatures[0]' must contain an enumerated value from AutocompleteAdditionalFeature"
  actual:   "'AdditionalFeatures' must contain an enumerated value from AutocompleteAdditionalFeature"

$.fieldList[0]: value_mismatch
  expected: {"name": "AdditionalFeatures[0]", "message": "'AdditionalFeatures[0]' must contain an enumerated value from AutocompleteAdditionalFeature"}
  actual:   {"name": "AdditionalFeatures", "message": "'AdditionalFeatures' must contain an enumerated value from AutocompleteAdditionalFeature"}

Status (400) and error class (ValidationException) agree; the message text and the required `fieldList[].name` differ in the omitted `[<index>]` element path. Model evidence: Autocomplete.AdditionalFeatures -> AutocompleteAdditionalFeatureList (list of enum AutocompleteAdditionalFeature, values ["Core"]); ValidationException.FieldList -> ValidationExceptionField{name required, message required}.

## Steps to Reproduce
1. git_clone() and boot the emulator built from the checkout.
2. POST /v2/autocomplete with a valid QueryText and an AdditionalFeatures list whose single element is NOT a member of AutocompleteAdditionalFeature (the only valid value is "Core"), e.g. body {"QueryText": "Seattl", "AdditionalFeatures": ["<not-an-enum-value>"]}.
3. Observe the 400 ValidationException body: `message` and `fieldList[0].name` name the member `AdditionalFeatures` with no element index.
4. Expected (AWS, as recorded): both name the failing element by its indexed path `AdditionalFeatures[0]`, i.e. message `'AdditionalFeatures[0]' must contain an enumerated value from AutocompleteAdditionalFeature` and fieldList[0].name `AdditionalFeatures[0]`.
5. Equivalent replay: replay_wire_corpus() and inspect fixture `autocomplete-validation-rejected`, step `task#5`.
