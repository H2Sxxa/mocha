use std::ffi::c_void;

use mocha_plugin_abi::{MochaModuleContext, MochaModuleProvider, MochaValue};

use crate::builtins::abi;

use super::{
    request::{self, QueryEnvelope, QueryKind},
    response,
};

pub fn provider() -> MochaModuleProvider {
    abi::json_module_provider(b"mocha/query", b"0.1.0", create)
}

unsafe extern "C" fn create(_context: *const MochaModuleContext) -> *mut c_void {
    abi::create_state(dispatch)
}

fn dispatch(function: &str, args: *const MochaValue, arg_count: usize) -> Result<String, String> {
    if function == "classes" {
        return response::classes();
    }
    let input = request::bytes(args, arg_count)?;
    let envelope: QueryEnvelope = serde_json::from_slice(input)
        .map_err(|error| format!("invalid mocha/query request: {error}"))?;
    match envelope.query {
        QueryKind::Class => response::class(&envelope.arguments),
        QueryKind::Method => response::method(&envelope.arguments),
        QueryKind::Field => response::field(&envelope.arguments),
        QueryKind::Classes => response::classes(),
    }
}
