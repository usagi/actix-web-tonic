//! Idempotent, race-free coordinated shutdown handle shared between `actix-web`, `tonic`, `Ctrl+C`, and user APIs.

use std::{
	future::Future,
	sync::{
		Arc, Mutex, PoisonError,
		atomic::{AtomicBool, Ordering},
	},
};

use tokio::sync::Notify;

/// Reason recorded on the first shutdown trigger of a [`ShutdownHandle`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShutdownReason {
	/// OS termination signal (`SIGINT` / `Ctrl+C`, or `SIGTERM` on Unix) was received.
	Signal,
	/// Application code called [`ShutdownHandle::shutdown`].
	Manual,
	/// The `actix-web` server exited or failed, triggering peer teardown.
	ActixExited,
	/// The `tonic` gRPC server exited or failed, triggering peer teardown.
	TonicExited,
}

impl ShutdownReason {
	/// Short static identifier suitable for structured logs.
	#[inline]
	#[must_use]
	pub const fn as_str(self) -> &'static str {
		match self {
			Self::Signal => "signal",
			Self::Manual => "manual",
			Self::ActixExited => "actix_exited",
			Self::TonicExited => "tonic_exited",
		}
	}
}

#[derive(Debug)]
struct ShutdownInner {
	notify: Notify,
	triggered: AtomicBool,
	reason: Mutex<Option<ShutdownReason>>,
}

/// Thread-safe, idempotent shutdown handle connecting `Ctrl+C`, programmatic shutdown endpoints,
/// `actix_web::dev::ServerHandle::stop(true)`, and `tonic`'s `.serve_with_shutdown(...)`.
///
/// Cloning a `ShutdownHandle` clones an internal `Arc` pointing to the same shared state.
#[derive(Debug, Clone)]
pub struct ShutdownHandle {
	inner: Arc<ShutdownInner>,
}

impl Default for ShutdownHandle {
	#[inline]
	fn default() -> Self {
		Self::new()
	}
}

impl ShutdownHandle {
	/// Creates a new un-triggered shutdown handle.
	#[must_use]
	pub fn new() -> Self {
		Self {
			inner: Arc::new(ShutdownInner {
				notify: Notify::new(),
				triggered: AtomicBool::new(false),
				reason: Mutex::new(None),
			}),
		}
	}

	/// Triggers coordinated graceful shutdown with [`ShutdownReason::Manual`].
	///
	/// Idempotent: returns `true` only on the first trigger across all clones.
	#[inline]
	#[allow(clippy::must_use_candidate)]
	pub fn shutdown(&self) -> bool {
		self.trigger(ShutdownReason::Manual)
	}

	/// Triggers coordinated graceful shutdown with a specific [`ShutdownReason`].
	///
	/// Idempotent: only the first call records `reason`, wakes all waiters, and returns `true`.
	#[allow(clippy::must_use_candidate)]
	pub fn trigger(&self, reason: ShutdownReason) -> bool {
		let mut guard = self.inner.reason.lock().unwrap_or_else(PoisonError::into_inner);
		if self.inner.triggered.load(Ordering::Relaxed) {
			return false;
		}
		*guard = Some(reason);
		self.inner.triggered.store(true, Ordering::Release);
		drop(guard);
		log::info!("actix-web-tonic shutdown triggered (reason={})", reason.as_str());
		self.inner.notify.notify_waiters();
		true
	}

	/// Returns `true` if shutdown has already been triggered.
	#[inline]
	#[must_use]
	pub fn is_triggered(&self) -> bool {
		self.inner.triggered.load(Ordering::Acquire)
	}

	/// Returns the [`ShutdownReason`] of the first trigger, or `None` if still running.
	#[must_use]
	pub fn reason(&self) -> Option<ShutdownReason> {
		if !self.is_triggered() {
			return None;
		}
		*self.inner.reason.lock().unwrap_or_else(PoisonError::into_inner)
	}

	/// Waits asynchronously until shutdown is triggered (returning immediately if already triggered).
	pub async fn wait(&self) {
		// Register the waiter *before* checking `is_triggered()` so no wakeup between check and await can be lost.
		let notified = self.inner.notify.notified();
		tokio::pin!(notified);
		if self.is_triggered() {
			return;
		}
		notified.await;
	}

	/// Returns an owned `'static` future that resolves when shutdown is triggered.
	///
	/// Designed to pass directly to `tonic::transport::Server`'s `.serve_with_shutdown(addr, shutdown.wait_owned())`.
	pub fn wait_owned(&self) -> impl Future<Output = ()> + Send + 'static + use<> {
		let cloned = self.clone();
		async move {
			cloned.wait().await;
		}
	}
}
