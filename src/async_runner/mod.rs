//! Asynchronous concurrent runners for `actix-web` and `tonic` / gRPC transports.

use std::{future::Future, time::Duration};

use actix_web::dev::Server as ActixServer;
use retrieve::mod_pub_use;
use to_unit::ToUnit;

use crate::{AError, ActixWebTonicError, ShutdownHandle, ShutdownReason, TError};

#[mod_pub_use(runner_actix_web, runner_tonic)]
/// Runs `actix_future` and `tonic_future` concurrently until `Ctrl+C` (or `SIGTERM` on Unix) is received
/// or either server exits.
///
/// If either server returns `Err(...)`, this function immediately stops waiting on the peer and returns
/// [`ActixWebTonicError::Either`] rather than hanging indefinitely.
///
/// For coordinated graceful draining of both servers (`ServerHandle::stop(true)` + `serve_with_shutdown`),
/// prefer [`run_coordinated`].
///
/// # Errors
///
/// Returns [`ActixWebTonicError::Either`] if either `actix_future` or `tonic_future` resolves to `Err`.
pub async fn async_main(
	actix_future: impl Future<Output = Result<(), AError>>,
	tonic_future: impl Future<Output = Result<(), TError>>,
) -> Result<(), ActixWebTonicError<TError>> {
	tokio::pin!(actix_future);
	tokio::pin!(tonic_future);

	tokio::select! {
		actix_res = &mut actix_future => match actix_res {
			Ok(()) => Ok(()),
			Err(err) => Err(ActixWebTonicError::Either {
				actix: Err(err),
				tonic: Ok(()),
			}),
		},
		tonic_res = &mut tonic_future => match tonic_res {
			Ok(()) => Ok(()),
			Err(err) => Err(ActixWebTonicError::Either {
				actix: Ok(()),
				tonic: Err(err),
			}),
		},
		() = wait_for_termination_signal() => {
			().to_unit();
			Ok(())
		}
	}
}

/// Runs an [`actix_web::dev::Server`] and a `tonic` (or custom `Routes` / `axum::serve` / `grpc`) server future
/// concurrently with **coordinated graceful shutdown**:
///
/// - Generic over the gRPC server's error type `E` (defaults to [`tonic::transport::Error`], while also supporting
///   `std::io::Error` when serving `tonic::service::Routes` via `axum::serve` or custom `hyper-util` / UDS listeners).
/// - When `shutdown` triggers (via [`ShutdownHandle::shutdown`], `SIGINT` / Unix `SIGTERM` when `handle_signals` is `true`,
///   or peer termination), `actix-web`'s `ServerHandle::stop(true)` and `tonic`'s shutdown future (`shutdown.wait_owned()`)
///   both drain in-flight HTTP and gRPC requests cleanly.
/// - Bounds total draining time by `graceful_timeout` so long-lived streaming RPCs cannot block container termination forever.
///
/// Tip: construct `HttpServer` with `.disable_signals()` when passing `handle_signals = true` so `ShutdownHandle`
/// acts as the single unified signal coordinator across both servers.
///
/// # Errors
///
/// Returns [`ActixWebTonicError::Either`] if either server resolves to `Err`.
pub async fn run_coordinated<F, TonicFut, E>(
	actix_server: ActixServer,
	tonic_factory: F,
	shutdown: ShutdownHandle,
	graceful_timeout: Duration,
	handle_signals: bool,
) -> Result<(), ActixWebTonicError<E>>
where
	F: FnOnce(ShutdownHandle) -> TonicFut,
	TonicFut: Future<Output = Result<(), E>>,
{
	let actix_handle = actix_server.handle();
	let tonic_future = tonic_factory(shutdown.clone());

	let signal_guard = if handle_signals {
		let sd = shutdown.clone();
		Some(tokio::spawn(async move {
			wait_for_termination_signal().await;
			sd.trigger(ShutdownReason::Signal);
		}))
	} else {
		None
	};

	tokio::pin!(actix_server);
	tokio::pin!(tonic_future);
	let shutdown_wait = shutdown.wait();
	tokio::pin!(shutdown_wait);

	let mut actix_out: Option<Result<(), AError>> = None;
	let mut tonic_out: Option<Result<(), E>> = None;

	tokio::select! {
		res = &mut actix_server => {
			actix_out = Some(res);
			shutdown.trigger(ShutdownReason::ActixExited);
		}
		res = &mut tonic_future => {
			tonic_out = Some(res);
			shutdown.trigger(ShutdownReason::TonicExited);
		}
		() = &mut shutdown_wait => {}
	}

	if let Some(task) = signal_guard {
		task.abort();
	}

	// Drain remaining server(s) gracefully within `graceful_timeout`.
	// IMPORTANT: `actix_server` itself drives Actix's internal command channel, so `actix_handle.stop(true)`
	// and `&mut actix_server` MUST be polled concurrently via `tokio::join!`.
	let drain = async {
		let stop_actix = async {
			if actix_out.is_none() {
				let ((), res) = tokio::join!(actix_handle.stop(true), &mut actix_server);
				actix_out = Some(res);
			}
		};
		let stop_tonic = async {
			if tonic_out.is_none() {
				tonic_out = Some(tonic_future.await);
			}
		};
		tokio::join!(stop_actix, stop_tonic);
	};

	if tokio::time::timeout(graceful_timeout, drain).await.is_err() {
		log::warn!(
			"actix-web-tonic graceful shutdown timed out after {:.1}s; forcing stop.",
			graceful_timeout.as_secs_f64()
		);
		if actix_out.is_none() {
			let _ = tokio::time::timeout(Duration::from_secs(2), async {
				tokio::join!(actix_handle.stop(false), &mut actix_server)
			})
			.await;
		}
	}

	let final_actix = actix_out.unwrap_or(Ok(()));
	let final_tonic = tonic_out.unwrap_or(Ok(()));

	match (&final_actix, &final_tonic) {
		(Ok(()), Ok(())) => Ok(()),
		_ => Err(ActixWebTonicError::Either {
			actix: final_actix,
			tonic: final_tonic,
		}),
	}
}
