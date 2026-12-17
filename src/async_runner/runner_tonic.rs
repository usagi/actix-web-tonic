//! `tonic` future runner with race-free OS termination signal (`SIGINT` / Unix `SIGTERM`) cancellation.

use std::future::Future;

use tonic::transport::Error;

/// Waits for an OS termination signal (`Ctrl+C` / `SIGINT` on all platforms, plus `SIGTERM` on Unix
/// for Docker / Kubernetes / systemd graceful container shutdown).
pub(crate) async fn wait_for_termination_signal() {
	#[cfg(unix)]
	{
		use tokio::signal::unix::{SignalKind, signal};
		match signal(SignalKind::terminate()) {
			Ok(mut sigterm) => {
				tokio::select! {
					_ = tokio::signal::ctrl_c() => {}
					_ = sigterm.recv() => {}
				}
			}
			Err(_) => {
				let _ = tokio::signal::ctrl_c().await;
			}
		}
	}
	#[cfg(not(unix))]
	{
		let _ = tokio::signal::ctrl_c().await;
	}
}

/// Runs `tonic_future` until it finishes or an OS termination signal (`SIGINT` / Unix `SIGTERM`) is received.
///
/// Unlike `v1.0.0`, if `tonic_future` finishes or fails early (for example on a port bind error),
/// this function returns immediately instead of hanging until `Ctrl+C`.
///
/// # Errors
///
/// Propagates any [`tonic::transport::Error`] returned by `tonic_future`.
pub async fn tokio_main(tonic_future: impl Future<Output = Result<(), Error>>) -> Result<(), Error> {
	tokio::pin!(tonic_future);
	tokio::select! {
		res = &mut tonic_future => res,
		() = wait_for_termination_signal() => Ok(()),
	}
}
