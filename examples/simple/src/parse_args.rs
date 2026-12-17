/// Parses CLI arguments: `[addr] [port_actix] [port_tonic]`
/// Defaults to `("[::1]", 50000, 50001)`.
pub fn parse() -> (String, u16, u16) {
	let mut args = std::env::args().skip(1);
	let addr = args.next().unwrap_or_else(|| String::from("[::1]"));
	let port_actix = args.next().and_then(|s| s.parse::<u16>().ok()).unwrap_or(50000);
	let port_tonic = args.next().and_then(|s| s.parse::<u16>().ok()).unwrap_or(50001);
	(addr, port_actix, port_tonic)
}
