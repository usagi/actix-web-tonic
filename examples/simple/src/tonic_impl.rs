#[allow(clippy::pedantic)]
pub mod hello_world {
	tonic::include_proto!("helloworld");
}

use hello_world::{HelloReply, HelloRequest, greeter_server::Greeter};
use tonic::{Request, Response, Status};

#[derive(Debug, Default)]
pub struct MyGreeter;

#[tonic::async_trait]
impl Greeter for MyGreeter {
	async fn say_hello(&self, request: Request<HelloRequest>) -> Result<Response<HelloReply>, Status> {
		log::info!("Got gRPC request: {request:?}");
		let reply = HelloReply {
			message: format!("Hello {}!", request.into_inner().name),
		};
		Ok(Response::new(reply))
	}
}
