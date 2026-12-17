mod actix_impl;
mod parse_args;
mod tonic_impl;

use std::num::NonZeroUsize;

use actix_web::{App, HttpServer, web};
use actix_web_tonic::{ActixWebTonicError, RunnerConfig, ShutdownHandle, invoke_coordinated};
use simple_logger::SimpleLogger;
use tonic::transport::Server;
use tonic_impl::{MyGreeter, hello_world::greeter_server::GreeterServer};

fn main() -> Result<(), ActixWebTonicError> {
	SimpleLogger::new()
		.with_colors(true)
		.with_utc_timestamps()
		.with_level(log::LevelFilter::Info)
		.init()
		.expect("failed to initialize SimpleLogger");

	let (addr, port_actix, port_tonic) = parse_args::parse();
	log::info!("addr={addr}, port_actix={port_actix}, port_tonic={port_tonic}");

	let total_cpus = std::thread::available_parallelism().map_or(2, NonZeroUsize::get);
	let actix_workers = (total_cpus / 4).max(1);
	let tonic_workers = total_cpus.saturating_sub(actix_workers).max(1);

	let shutdown = ShutdownHandle::new();
	let config = RunnerConfig::with_tokio_workers(tonic_workers);

	invoke_coordinated(config, shutdown, move |sd| {
		let sd_data = web::Data::new(sd.clone());
		let actix_server = HttpServer::new(move || {
			App::new()
				.app_data(sd_data.clone())
				.service(actix_impl::index)
				.service(actix_impl::shutdown_endpoint)
				.route("/teapot", web::get().to(actix_impl::teapot))
		})
		.disable_signals()
		.bind(format!("{addr}:{port_actix}"))
		.map_err(ActixWebTonicError::Runtime)?
		.workers(actix_workers)
		.run();

		let grpc_addr = format!("{addr}:{port_tonic}")
			.parse()
			.map_err(|e| ActixWebTonicError::Runtime(std::io::Error::new(std::io::ErrorKind::InvalidInput, e)))?;

		let tonic_future = Server::builder()
			.add_service(GreeterServer::new(MyGreeter))
			.serve_with_shutdown(grpc_addr, sd.wait_owned());

		Ok((actix_server, tonic_future))
	})
}
