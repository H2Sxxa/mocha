use mocha_plugin_abi::MochaValue;
use serde::Deserialize;

#[derive(Debug, Default, Deserialize)]
pub(super) struct QueryRequest {
    pub(super) name: Option<String>,
    pub(super) class: Option<String>,
    pub(super) loader_id: Option<u64>,
    pub(super) method: Option<String>,
    pub(super) field: Option<String>,
    pub(super) descriptor: Option<String>,
}

#[derive(Debug, Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub(super) enum QueryKind {
    Class,
    Method,
    Field,
    Classes,
}

#[derive(Debug, Deserialize)]
pub(super) struct QueryEnvelope {
    pub(super) query: QueryKind,
    #[serde(default)]
    pub(super) arguments: QueryRequest,
}

pub(super) fn bytes<'a>(args: *const MochaValue, arg_count: usize) -> Result<&'a [u8], String> {
    if arg_count == 0 {
        return Err("mocha/query requires a JSON request argument".to_string());
    }
    if args.is_null() {
        return Err("mocha/query argument pointer is null".to_string());
    }
    let args = unsafe { std::slice::from_raw_parts(args, arg_count) };
    unsafe { args[0].as_bytes() }
        .ok_or_else(|| "mocha/query expects a bytes or JSON argument".to_string())
}
