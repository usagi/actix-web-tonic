//! Rust gRPC client example calling the `Greeter` service hosted by `actix-web-tonic` (Issue #4).
//!
//! Start the server first (`cargo run --bin server`), then in another terminal run:
//! `cargo run --bin client`

#[allow(clippy::pedantic)]
pub mod hello_world {
	tonic::include_proto!("helloworld");
}

use hello_world::{HelloRequest, greeter_client::GreeterClient};
use tonic::Request;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
	let endpoint = std::env::args().nth(1).unwrap_or_else(|| String::from("http://[::1]:50001"));

	let mut client = GreeterClient::connect(endpoint.clone()).await?;
	let response = client
		.say_hello(Request::new(HelloRequest {
			name: String::from("Tonic from Rust"),
		}))
		.await?;

	println!("gRPC reply from {endpoint}: {}", response.into_inner().message);
	Ok(())
}
