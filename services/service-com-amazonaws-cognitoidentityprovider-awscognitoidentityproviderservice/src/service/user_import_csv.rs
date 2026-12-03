// SPDX-License-Identifier: CC0-1.0

//! Where the CSV upload target of a user import job is served, and the claim boundary that
//! keeps it there.
//!
//! `UserImportJobType.PreSignedUrl` is "the Amazon S3 pre-signed URL for CSV upload", so
//! the address a job publishes is an address of the OBJECT STORE this emulator serves
//! ([`crate::state::user_import_csv_upload_url`]): the store claims the `PUT` a client makes
//! with it, the emulator's front door verifies the pre-signed signature that address carries
//! — the signature itself, its window, the method, the object path, the host and the
//! encryption header it binds — and only then does the store hold the object and answer 200;
//! a write presenting anything else is refused in the store's own REST error document.
//! `StartUserImportJob` then imports the object the store holds
//! ([`crate::state::uploaded_user_import_csv`]).
//!
//! This endpoint therefore serves no part of that upload, verifies no signature of its own
//! (the emulator verifies every request signature at its front door), and claims no request
//! addressed to the store: a request whose routing key names the object store is the store's
//! ([`super::EmulatedService::can_handle`]), and this module holds the check that keeps it
//! so — the one way a published address could stop being redeemable is this endpoint
//! claiming the request it belongs to.

#[cfg(test)]
mod tests {
    use smithy_server_runtime::Service;

    /// The query a SigV4 QUERY-PRESIGNED address carries its credential scope in, which is
    /// what routes the request a client makes with it.
    const CREDENTIAL_FIELD: &str = "X-Amz-Credential";

    /// RULE: the upload address of a user import job is the OBJECT STORE's, so this endpoint
    /// claims no request made with one — whatever its path looks like — while it still claims
    /// the API calls of its own signing name.
    ///
    /// The rows differ along what the rule generalises over: the method, and whose signing
    /// name the request's credential scope names.
    #[test]
    fn the_upload_address_of_an_import_job_is_not_claimed_by_this_endpoint() {
        let engine = ::std::sync::Arc::new(::engine::InMemoryEngine::new());
        let service = crate::EmulatedService::new(engine);
        // The path form `crate::state::user_import_csv_upload_url` signs: the import
        // bucket of this account and Region, and the object key of one pool's job.
        let bucket = crate::state::user_import_csv_bucket("us-east-1");
        let key = crate::state::user_import_csv_key("us-east-1_Example1", "import-example-1")
            .expect("the ids of this test are ids this service mints");
        let object = format!("/{bucket}/{key}");
        let rows: [(&str, &str, &str, &str, bool); 4] = [
            (
                "the pre-signed PUT of the CSV file, signed for the object store",
                "PUT",
                &object,
                "s3",
                false,
            ),
            (
                "a read of the same object, signed for the object store",
                "GET",
                &object,
                "s3",
                false,
            ),
            (
                "a write to that path signed for the object store under another path",
                "PUT",
                "/some-other-bucket/some-other-key",
                "s3",
                false,
            ),
            (
                "an API call of this service's own signing name",
                "POST",
                "/",
                "cognito-idp",
                true,
            ),
        ];
        for (case, method, path, signing_name, claimed) in rows {
            let uri = format!(
                "{path}?{CREDENTIAL_FIELD}=AKIDEXAMPLE%2F20260101%2Fus-east-1%2F{signing_name}\
                 %2Faws4_request&X-Amz-Algorithm=AWS4-HMAC-SHA256"
            );
            let request = ::http::Request::builder()
                .method(method)
                .uri(uri.as_str())
                .header("host", "cognito-idp.us-east-1.amazonaws.com")
                .body(())
                .expect("the test request is well formed");
            let (parts, ()) = request.into_parts();
            let actual = service.can_handle(&parts);
            assert_eq!(
                actual, claimed,
                "case {case:?}: expected this endpoint to {} the request, got {actual}",
                if claimed { "claim" } else { "leave" }
            );
        }
    }
}
