fn main() -> Result<(), Box<dyn std::error::Error>> {
	let mut prost_cfg = prost_build::Config::new();
	prost_cfg.protoc_executable(protoc_bin_vendored::protoc_bin_path()?);
	tonic_prost_build::configure().compile_with_config(prost_cfg, &["proto/helloworld.proto"], &["proto"])?;
	Ok(())
}
