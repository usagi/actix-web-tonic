//! Legacy-compatible `actix-web` future runner helper.

use std::{future::Future, io::Error};

/// Awaits an `actix-web` server future.
///
/// # Errors
///
/// Propagates any [`std::io::Error`] returned by `actix_future`.
pub async fn actix_main(actix_future: impl Future<Output = Result<(), Error>>) -> std::io::Result<()> {
	actix_future.await
}
