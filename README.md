[![github]](https://github.com/usagi/actix-web-tonic)&ensp;[![crates-io]](https://crates.io/crates/actix-web-tonic)&ensp;[![docs-rs]](https://docs.rs/actix-web-tonic)&ensp;[![ci]](https://github.com/usagi/actix-web-tonic/actions/workflows/ci.yml)

[github]: https://img.shields.io/badge/github-8da0cb?style=for-the-badge&labelColor=555555&logo=github
[crates-io]: https://img.shields.io/badge/crates.io-fc8d62?style=for-the-badge&labelColor=555555&logo=rust
[docs-rs]: https://img.shields.io/badge/docs.rs-66c2a5?style=for-the-badge&labelColor=555555&logo=docs.rs
[ci]: https://img.shields.io/github/actions/workflow/status/usagi/actix-web-tonic/ci.yml?style=for-the-badge&labelColor=555555&logo=githubactions&label=CI

![actix-web-tonic](https://imgur.com/5qaPfr3.png)

# actix-web-tonic

Concurrent runner and coordinated graceful-shutdown bridge for **[`actix-web`](https://crates.io/crates/actix-web)** (`4.x`) HTTP/WebSocket servers and **[`tonic`](https://crates.io/crates/tonic)** (`0.14`) gRPC servers inside a single Rust process.

## Highlights (`v2.0.0`)

- **Coordinated Graceful Shutdown (`ShutdownHandle`)**: Unifies `Ctrl+C` (`SIGINT`), Unix `SIGTERM` (`docker stop` / Kubernetes / systemd), programmatic shutdown endpoints (`shutdown.shutdown()`), `actix_web::dev::ServerHandle::stop(true)`, and `tonic`'s `.serve_with_shutdown(addr, shutdown.wait_owned())` so in-flight HTTP and gRPC requests drain cleanly together.
- **Mutual Fail-Fast Supervision**: If either server fails to bind or exits unexpectedly, the peer is immediately signaled to drain within a configurable timeout instead of hanging half-alive.
- **Aligned with Latest `tonic 0.14` (`grpc/grpc-rust`)**:
  - Depends only on `tonic`'s minimal `features = ["server"]` (without pulling in `router`/`axum`, `channel`, or `prost` into `actix-web-tonic` itself).
  - Generic `ActixWebTonicError<E = tonic::transport::Error>` supports both `tonic::transport::Server` out of the box and custom transports such as `tonic::service::Routes::into_axum_router()` on `axum::serve` (`std::io::Error`), Unix domain sockets, and future `grpc/grpc-rust` server transports.
- **Backward-Compatible `invoke` & `async_main`**: Existing `actix_web_tonic::invoke(actix_future, tonic_future, workers)` call sites continue to work (and `workers = 0` now auto-detects CPU parallelism).

## Server Usage (Recommended Coordinated Mode)

```rust
use actix_web::{App, HttpResponse, HttpServer, http::StatusCode, web};
use actix_web_tonic::{ActixWebTonicError, RunnerConfig, ShutdownHandle, invoke_coordinated};
use tonic::transport::Server;

fn main() -> Result<(), ActixWebTonicError> {
	let shutdown = ShutdownHandle::new();
	let config = RunnerConfig::with_tokio_workers(0); // 0 = auto-detect available CPU cores

	invoke_coordinated(config, shutdown, |sd| {
		let actix_server = HttpServer::new(|| {
			App::new().route(
				"/teapot",
				web::get().to(|| async { HttpResponse::build(StatusCode::IM_A_TEAPOT).body("I like a green tea.🍵") }),
			)
		})
		.disable_signals() // let `ShutdownHandle` coordinate Ctrl+C across both servers
		.bind("[::1]:50000")
		.map_err(ActixWebTonicError::Runtime)?
		.workers(2)
		.run();

		let grpc_addr = "[::1]:50001".parse().unwrap();
		let tonic_future = Server::builder()
			.add_service(GreeterServer::new(MyGreeter::default()))
			.serve_with_shutdown(grpc_addr, sd.wait_owned());

		Ok((actix_server, tonic_future))
	})
}
```

## Calling the gRPC Service from Another Rust Program (gRPC Client)

Because `actix-web-tonic` runs standard `tonic` over HTTP/2 on your configured gRPC port (e.g. `[::1]:50001`), any `tonic`-generated client connects directly using `http://` (or `https://` with TLS):

1. Add `tonic`, `prost`, `tonic-prost`, and `tokio` to your client crate's `Cargo.toml` (with `tonic-prost-build` in `[build-dependencies]` compiling the shared `.proto` file).
2. Connect and invoke RPC methods with the generated `<Service>Client`:

```rust
pub mod hello_world {
	tonic::include_proto!("helloworld");
}

use hello_world::{HelloRequest, greeter_client::GreeterClient};
use tonic::Request;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
	let mut client = GreeterClient::connect("http://[::1]:50001").await?;
	let reply = client
		.say_hello(Request::new(HelloRequest {
			name: String::from("Tonic from Rust"),
		}))
		.await?;

	println!("RESPONSE = {}", reply.into_inner().message);
	Ok(())
}
```

A complete runnable server + Rust gRPC client project is included in **[`examples/simple/`](examples/simple/)**:

```sh
cd examples/simple
# Terminal 1 — start concurrent actix-web (:50000) + tonic gRPC (:50001) server:
cargo run --bin server

# Terminal 2 — call the gRPC service from Rust:
cargo run --bin client

# Or test via curl / grpcurl:
curl http://[::1]:50000/teapot -v
grpcurl -plaintext -import-path ./proto -proto helloworld.proto -d '{"name": "Tonic"}' '[::1]:50001' helloworld.Greeter/SayHello
```

## `tonic 0.14` (`grpc/grpc-rust`) Notes & Custom Transports

- **`tonic-prost` / `tonic-prost-build` (`0.14+`)**: Since `tonic 0.14` (now maintained under [`grpc/grpc-rust`](https://github.com/grpc/grpc-rust)), `prost` codecs and codegen live in `tonic-prost` and `tonic-prost-build` (`tonic_prost_build::configure().compile_protos(...)`). See [`examples/simple/Cargo.toml`](examples/simple/Cargo.toml) and [`examples/simple/build.rs`](examples/simple/build.rs) for a ready-to-copy setup.
- **`tonic-web` / `tonic-health` / `tonic-reflection` / TLS**: Works seamlessly with all `tonic 0.14` layers and modular TLS features (`tls-aws-lc`, `tls-ring`, `tls-native-roots`, `tls-webpki-roots`).
- **Custom Transports (`Routes::into_axum_router()`, `axum::serve`, UDS)**: `invoke_coordinated` and `async_runner::run_coordinated` are generic over the gRPC error type `E` (`ActixWebTonicError<E = tonic::transport::Error>`). For example, serving `tonic::service::Routes` over `axum::serve` (`Result<(), std::io::Error>`) works directly with `.with_graceful_shutdown(sd.wait_owned())` and `Result<(), ActixWebTonicError<std::io::Error>>`.

## License

- [MIT](LICENSE.md)

## Author

- USAGI.NETWORK / Usagi Ito <https://usagi.network>
