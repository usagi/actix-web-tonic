//! Integration tests verifying concurrent `actix-web` HTTP + `tonic` gRPC serving,
//! Rust gRPC client calls (Issue #4), coordinated `ShutdownHandle` teardown, and fail-fast error handling.

use std::{
	convert::Infallible,
	future::Future,
	io,
	net::TcpListener,
	pin::Pin,
	task::{Context, Poll},
	time::Duration,
};

use actix_web::{App, HttpResponse, HttpServer, http::StatusCode, web};
use actix_web_tonic::{
	ActixWebTonicError, ShutdownHandle, ShutdownReason,
	async_runner::{async_main, run_coordinated},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tonic::{
	Request, Response, Status,
	body::Body,
	codegen::http::{Request as HttpRequest, Response as HttpResponseTonic, uri::PathAndQuery},
	server::NamedService,
	transport::{Channel, Server},
};
use tonic_prost::ProstCodec;

#[derive(Clone, PartialEq, prost::Message)]
struct EchoRequest {
	#[prost(string, tag = "1")]
	name: String,
}

#[derive(Clone, PartialEq, prost::Message)]
struct EchoReply {
	#[prost(string, tag = "1")]
	message: String,
}

#[derive(Clone, Default)]
struct EchoGrpcService;

impl NamedService for EchoGrpcService {
	const NAME: &'static str = "test.Echo";
}

impl tonic::codegen::Service<HttpRequest<Body>> for EchoGrpcService {
	type Response = HttpResponseTonic<Body>;
	type Error = Infallible;
	type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

	fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
		Poll::Ready(Ok(()))
	}

	fn call(&mut self, req: HttpRequest<Body>) -> Self::Future {
		Box::pin(async move {
			let mut grpc = tonic::server::Grpc::new(ProstCodec::<EchoReply, EchoRequest>::default());
			let res = grpc.unary(EchoUnaryHandler, req).await;
			Ok(res)
		})
	}
}

struct EchoUnaryHandler;

impl tonic::server::UnaryService<EchoRequest> for EchoUnaryHandler {
	type Response = EchoReply;
	type Future = Pin<Box<dyn Future<Output = Result<Response<Self::Response>, Status>> + Send>>;

	fn call(&mut self, request: Request<EchoRequest>) -> Self::Future {
		Box::pin(async move {
			let who = request.into_inner().name;
			Ok(Response::new(EchoReply {
				message: format!("Hello {who}!"),
			}))
		})
	}
}

#[actix_web::test]
async fn coordinated_http_and_rust_grpc_client_roundtrip_and_graceful_shutdown() {
	// Reserve two free loopback ports
	let std_http_listener = TcpListener::bind("127.0.0.1:0").expect("bind http port");
	let http_addr = std_http_listener.local_addr().expect("http local_addr");

	let tmp_grpc = TcpListener::bind("127.0.0.1:0").expect("reserve grpc port");
	let grpc_addr = tmp_grpc.local_addr().expect("grpc local_addr");
	drop(tmp_grpc);

	let shutdown = ShutdownHandle::new();
	let runner_shutdown = shutdown.clone();

	let actix_server = HttpServer::new(|| {
		App::new().route(
			"/teapot",
			web::get().to(|| async { HttpResponse::build(StatusCode::IM_A_TEAPOT).body("I like a green tea.") }),
		)
	})
	.disable_signals()
	.listen(std_http_listener)
	.expect("actix listen")
	.workers(1)
	.run();

	let server_task = tokio::spawn(async move {
		run_coordinated(
			actix_server,
			move |sd| {
				// Exercises Tonic 0.14's direct router-less 3-argument `Server::serve_with_shutdown(addr, svc, signal)`
				Server::builder().serve_with_shutdown(grpc_addr, EchoGrpcService, sd.wait_owned())
			},
			runner_shutdown,
			Duration::from_secs(5),
			false,
		)
		.await
	});

	tokio::time::sleep(Duration::from_millis(80)).await;

	// 1. Verify Actix-Web HTTP response
	let mut tcp = tokio::net::TcpStream::connect(http_addr).await.expect("connect http");
	tcp.write_all(b"GET /teapot HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
		.await
		.expect("write http");
	let mut raw_http = String::new();
	tcp.read_to_string(&mut raw_http).await.expect("read http");
	assert!(raw_http.starts_with("HTTP/1.1 418"), "unexpected HTTP status: {raw_http}");
	assert!(raw_http.contains("I like a green tea."));

	// 2. Verify Rust Tonic gRPC client call (Issue #4)
	let endpoint = format!("http://{grpc_addr}");
	let channel = Channel::from_shared(endpoint)
		.expect("valid endpoint")
		.connect()
		.await
		.expect("connect tonic channel");
	let mut grpc_client = tonic::client::Grpc::new(channel);
	grpc_client.ready().await.expect("grpc ready");
	let codec = ProstCodec::<EchoRequest, EchoReply>::default();
	let path = PathAndQuery::from_static("/test.Echo/SayHello");
	let reply = grpc_client
		.unary(
			Request::new(EchoRequest {
				name: String::from("RustClient"),
			}),
			path,
			codec,
		)
		.await
		.expect("unary gRPC call")
		.into_inner();
	assert_eq!(reply.message, "Hello RustClient!");
	drop(grpc_client);

	// 3. Trigger programmatic graceful shutdown and verify immediate clean exit of both servers
	assert!(shutdown.shutdown());
	assert!(!shutdown.shutdown(), "second trigger must be idempotent false");
	assert_eq!(shutdown.reason(), Some(ShutdownReason::Manual));

	let exit_res = tokio::time::timeout(Duration::from_secs(3), server_task)
		.await
		.expect("servers exited within timeout")
		.expect("join server_task");
	assert!(exit_res.is_ok(), "expected clean Ok(()), got {exit_res:?}");
}

#[tokio::test]
async fn early_server_error_returns_immediately_without_hanging_for_ctrl_c() {
	let failing_actix = async { Err(io::Error::new(io::ErrorKind::AddrInUse, "simulated bind conflict")) };
	let never_ending_tonic = std::future::pending::<Result<(), tonic::transport::Error>>();

	let res = tokio::time::timeout(Duration::from_millis(500), async_main(failing_actix, never_ending_tonic))
		.await
		.expect("async_main must not hang waiting for Ctrl+C on early error");

	match res {
		Err(ActixWebTonicError::Either {
			actix: Err(err),
			tonic: Ok(()),
		}) => assert_eq!(err.kind(), io::ErrorKind::AddrInUse),
		other => panic!("expected Either with AddrInUse, got {other:?}"),
	}
}

#[actix_web::test]
async fn coordinated_custom_io_error_transport_compatibility() {
	let std_http_listener = TcpListener::bind("127.0.0.1:0").expect("bind http port");
	let custom_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind custom transport");
	let custom_addr = custom_listener.local_addr().expect("custom local_addr");

	let shutdown = ShutdownHandle::new();
	let runner_shutdown = shutdown.clone();

	let actix_server = HttpServer::new(|| App::new().route("/ok", web::get().to(|| async { "ok" })))
		.disable_signals()
		.listen(std_http_listener)
		.expect("actix listen")
		.workers(1)
		.run();

	// Simulates a custom transport returning `io::Result<()>` (such as `axum::serve` with
	// `tonic::service::Routes::into_axum_router()` or a Unix domain socket transport).
	let task = tokio::spawn(async move {
		run_coordinated::<_, _, io::Error>(
			actix_server,
			move |sd| async move {
				let wait = sd.wait_owned();
				tokio::pin!(wait);
				loop {
					tokio::select! {
						accepted = custom_listener.accept() => {
							let (mut sock, _) = accepted?;
							sock.write_all(b"pong").await?;
						}
						() = &mut wait => return Ok(()),
					}
				}
			},
			runner_shutdown,
			Duration::from_secs(3),
			false,
		)
		.await
	});

	tokio::time::sleep(Duration::from_millis(40)).await;

	let mut client = tokio::net::TcpStream::connect(custom_addr).await.expect("connect custom");
	let mut buf = [0_u8; 4];
	client.read_exact(&mut buf).await.expect("read pong");
	assert_eq!(&buf, b"pong");
	drop(client);

	shutdown.shutdown();
	let res: Result<(), ActixWebTonicError<io::Error>> = tokio::time::timeout(Duration::from_secs(3), task)
		.await
		.expect("custom transport drained")
		.expect("join custom task");
	assert!(res.is_ok(), "expected Ok(()), got {res:?}");
}
