pub mod inference;
pub mod init;

pub use inference::{
    InferredContract, detect_excludes, detect_isolated, detect_service_dirs, infer_contract, infer_layers,
};
pub use init::{InitOptions, render_contract_toml, run_init, write_contract};

#[cfg(test)]
#[path = "inference_tests.rs"]
mod inference_tests;

#[cfg(test)]
#[path = "init_tests.rs"]
mod init_tests;
