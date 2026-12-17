//! Error definitions for `actix-web-tonic`.

use std::{
	fmt::{self, Debug, Display, Formatter},
	io::Error as AError,
};

use tonic::transport::Error as TError;

/// Error returned when starting the Tokio/Actix runtime or when either `actix-web` or the gRPC server
/// (`tonic::transport::Server`, `axum::serve` with `tonic::service::Routes`, etc.) terminates with an error.
///
/// The type parameter `E` defaults to [`tonic::transport::Error`] so `Result<(), ActixWebTonicError>` works
/// unchanged with `tonic::transport::Server`, while custom transports (such as `axum::serve` returning
/// [`std::io::Error`] or future `grpc` server transports) can use `ActixWebTonicError<E>`.
#[derive(Debug)]
pub enum ActixWebTonicError<E = TError> {
	/// Failed to initialize the Tokio runtime or server setup closure before serving.
	Runtime(AError),
	/// One or both of the `actix-web` and `tonic` / gRPC servers exited with an error.
	Either {
		/// Result of the `actix-web` server future.
		actix: Result<(), AError>,
		/// Result of the `tonic` / gRPC server future.
		tonic: Result<(), E>,
	},
}

impl<E: Debug> Display for ActixWebTonicError<E> {
	fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
		match self {
			Self::Runtime(err) => write!(f, "failed to initialize Tokio/Actix runtime: {err}"),
			Self::Either { actix, tonic } => {
				write!(f, "actix-web or tonic exited with an error; actix=`{actix:?}` tonic=`{tonic:?}`")
			}
		}
	}
}

impl<E> std::error::Error for ActixWebTonicError<E>
where
	E: std::error::Error + 'static,
{
	fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
		match self {
			Self::Runtime(err) | Self::Either { actix: Err(err), .. } => Some(err),
			Self::Either { tonic: Err(err), .. } => Some(err),
			Self::Either {
				actix: Ok(()),
				tonic: Ok(()),
			} => None,
		}
	}
}
