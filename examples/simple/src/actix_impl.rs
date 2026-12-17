use actix_web::{HttpRequest, HttpResponse, Responder, get, http::StatusCode, post, web};
use actix_web_tonic::ShutdownHandle;

#[get("/")]
pub async fn index(_req: HttpRequest) -> impl Responder {
	"Welcome!"
}

pub async fn teapot(_req: HttpRequest) -> impl Responder {
	HttpResponse::build(StatusCode::IM_A_TEAPOT).body("I like a green tea.🍵")
}

#[post("/shutdown")]
pub async fn shutdown_endpoint(shutdown: web::Data<ShutdownHandle>) -> impl Responder {
	shutdown.shutdown();
	"Shutting down both actix-web and tonic..."
}
