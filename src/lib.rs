//! Concurrent runner and coordinated graceful-shutdown bridge for [`actix_web`] HTTP/WebSocket servers
//! and [`tonic`] gRPC servers inside a single Rust binary.
//!
//! ## Recommended Coordinated Usage (`v2.0+`)
//!
//! [`invoke_coordinated`] (or [`async_runner::run_coordinated`] inside an existing async runtime) wires a
//! shared [`ShutdownHandle`] to both `actix_web::dev::ServerHandle::stop(true)` and `tonic`'s
//! `.serve_with_shutdown(addr, shutdown.wait_owned())`, ensuring:
//!
//! 1. Both servers are constructed **inside** an active Tokio reactor.
//! 2. `Ctrl+C` (`SIGINT`), Unix `SIGTERM` (`docker stop` / Kubernetes), or [`ShutdownHandle::shutdown`] gracefully drains both HTTP and gRPC in-flight requests.
//! 3. An early bind/startup error on either server immediately tears down the peer instead of hanging.
//! 4. Generic over the gRPC server error `E` ([`ActixWebTonicError<E>`], defaulting to [`tonic::transport::Error`]), supporting both `tonic::transport::Server` and custom transports such as `tonic::service::Routes::into_axum_router()` on `axum::serve` (`std::io::Error`).
//!
//! ```no_run
//! use actix_web::{App, HttpServer, web};
//! use actix_web_tonic::{ActixWebTonicError, RunnerConfig, ShutdownHandle, invoke_coordinated};
//!
//! fn main() -> Result<(), ActixWebTonicError> {
//!     let shutdown = ShutdownHandle::new();
//!     invoke_coordinated(RunnerConfig::default(), shutdown, |sd| {
//!         let actix = HttpServer::new(|| App::new().route("/health", web::get().to(|| async { "ok" })))
//!             .disable_signals()
//!             .bind("127.0.0.1:50000")
//!             .map_err(ActixWebTonicError::Runtime)?
//!             .workers(2)
//!             .run();
//!
//!         // Replace with `tonic::transport::Server::builder().add_service(...).serve_with_shutdown(addr, sd.wait_owned())`
//!         let tonic = async move {
//!             sd.wait().await;
//!             Ok(())
//!         };
//!         Ok((actix, tonic))
//!     })
//! }
//! ```

use std::{future::Future, io::Error as AError, num::NonZeroUsize, time::Duration};

use actix_web::dev::Server as ActixServer;
use retrieve::{mod_pub_use, pub_mod};
use tonic::transport::Error as TError;

/// Runtime and graceful-shutdown configuration for [`invoke_coordinated`].
#[derive(Debug, Clone)]
pub struct RunnerConfig {
	/// Number of Tokio multi-thread worker threads (`0` auto-detects `std::thread::available_parallelism`).
	pub tokio_worker_threads: usize,
	/// Thread name assigned to Tokio worker threads.
	pub thread_name: String,
	/// Maximum time allowed for in-flight HTTP and gRPC requests to drain after shutdown is triggered.
	pub graceful_shutdown_timeout: Duration,
	/// Whether to automatically listen for OS termination signals (`Ctrl+C` / `SIGINT` on all platforms,
	/// plus `SIGTERM` on Unix for Docker / Kubernetes / systemd) and trigger graceful shutdown.
	pub handle_ctrl_c: bool,
}

impl Default for RunnerConfig {
	fn default() -> Self {
		Self {
			tokio_worker_threads: 0,
			thread_name: String::from("actix-web-tonic::tokio"),
			graceful_shutdown_timeout: Duration::from_secs(30),
			handle_ctrl_c: true,
		}
	}
}

impl RunnerConfig {
	/// Creates a configuration with an explicit Tokio worker thread count (`0` = auto-detect).
	#[must_use]
	pub fn with_tokio_workers(tokio_worker_threads: usize) -> Self {
		Self {
			tokio_worker_threads,
			..Self::default()
		}
	}

	fn resolved_worker_threads(&self) -> usize {
		if self.tokio_worker_threads == 0 {
			std::thread::available_parallelism().map_or(2, NonZeroUsize::get)
		} else {
			self.tokio_worker_threads
		}
	}
}

#[pub_mod(async_runner)]
#[mod_pub_use(error, shutdown)]
/// Legacy `v1.x`-compatible synchronous entry point: builds a Tokio multi-thread runtime inside
/// `actix_web::rt::System` and runs `actix_future` and `tonic_future` concurrently.
///
/// Passing `0` for `tokio_worker_threads` automatically selects `std::thread::available_parallelism`.
///
/// # Errors
///
/// Returns [`ActixWebTonicError::Runtime`] if the Tokio runtime cannot be created, or
/// [`ActixWebTonicError::Either`] if either server exits with an error.
pub fn invoke(
	actix_future: impl Future<Output = Result<(), AError>>,
	tonic_future: impl Future<Output = Result<(), TError>>,
	tokio_worker_threads: usize,
) -> Result<(), ActixWebTonicError> {
	let cfg = RunnerConfig::with_tokio_workers(tokio_worker_threads);
	let workers = cfg.resolved_worker_threads();
	let thread_name = cfg.thread_name;

	log::info!("actix-web and tonic futures starting (tokio_worker_threads={workers}).");
	log::info!("(Note) Press SIGINT (Ctrl+C) to stop the server.");

	let rt = tokio::runtime::Builder::new_multi_thread()
		.enable_all()
		.worker_threads(workers)
		.thread_name(thread_name)
		.build()
		.map_err(ActixWebTonicError::Runtime)?;

	actix_web::rt::System::with_tokio_rt(|| rt).block_on(async_runner::async_main(actix_future, tonic_future))?;

	log::info!("actix-web and tonic futures have terminated.");
	Ok(())
}

/// Recommended synchronous entry point: initializes the Actix/Tokio multi-thread runtime **before**
/// invoking `build_servers`, then runs both servers with coordinated graceful shutdown via [`ShutdownHandle`].
///
/// Generic over the gRPC transport error `E` (defaults to [`tonic::transport::Error`] when returning
/// `Result<(), ActixWebTonicError>`, and accepts [`std::io::Error`] or any custom error type via
/// `Result<(), ActixWebTonicError<E>>` for `tonic::service::Routes` + `axum::serve`, Unix domain sockets, etc.).
///
/// # Errors
///
/// Returns [`ActixWebTonicError::Runtime`] if Tokio runtime initialization fails, any error returned by
/// `build_servers`, or [`ActixWebTonicError::Either`] if either server fails during execution.
pub fn invoke_coordinated<B, TonicFut, E>(
	config: RunnerConfig,
	shutdown: ShutdownHandle,
	build_servers: B,
) -> Result<(), ActixWebTonicError<E>>
where
	B: FnOnce(ShutdownHandle) -> Result<(ActixServer, TonicFut), ActixWebTonicError<E>>,
	TonicFut: Future<Output = Result<(), E>>,
{
	let workers = config.resolved_worker_threads();
	let timeout = config.graceful_shutdown_timeout;
	let handle_ctrl_c = config.handle_ctrl_c;

	let rt = tokio::runtime::Builder::new_multi_thread()
		.enable_all()
		.worker_threads(workers)
		.thread_name(config.thread_name)
		.build()
		.map_err(ActixWebTonicError::Runtime)?;

	actix_web::rt::System::with_tokio_rt(|| rt).block_on(async move {
		let (actix_server, tonic_future) = build_servers(shutdown.clone())?;
		async_runner::run_coordinated(actix_server, move |_| tonic_future, shutdown, timeout, handle_ctrl_c).await
	})
}
