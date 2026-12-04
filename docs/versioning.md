# Versioning

Mocha has three independent contracts:

| Contract | Version marker | Source of truth |
| --- | --- | --- |
| Patch package | `mocha.patch/v1` | `crates/mocha-core/src/patch.rs` and `model.rs` |
| Agent control channel | `mocha-control/v1` | `crates/mocha-core/src/control/versions/v1.rs` |
| Plugin ABI | `ABI_VERSION = 1` | `crates/mocha-plugin-abi/src/versions/v1.rs` |

## Policy

1. A published version is frozen. Do not change its layout in place.
2. A wire-incompatible change adds `v2.rs`.
3. `version.rs` re-exports the latest version.
4. Consumers that need a fixed layout import the frozen module directly.
5. The host rejects an unknown protocol or ABI version with an explicit error.

The project has not published a release yet, but the source layout follows the
same policy so that the first release can freeze stable contracts.

## Control Channel

The control channel is the CLI/agent link used to send a patch package and
receive an apply result.

The v1 flow is:

1. The CLI starts a loopback TCP listener and generates
   `tcp://127.0.0.1:<port>/<token>`.
2. The agent connects and sends:

   ```text
   mocha-control/v1 <token>
   ```

3. The CLI validates the token and sends a package frame.
4. The agent applies the package and sends a JSON result.

The package frame contains a big-endian file count, then for each file:

- big-endian path length
- UTF-8 relative path
- big-endian byte length
- file bytes

Paths must be relative, non-empty, and must not contain parent or root
components. The current frame reader also checks path limits and UTF-8 validity.

The result frame contains a big-endian JSON length followed by a serialized
`ControlResult`.

The latest protocol can be imported through `mocha_core::control::*`. A
consumer that must pin the v1 layout can import
`mocha_core::control::versions::v1::*`.

## Plugin ABI

The plugin ABI is the C-compatible boundary between the agent and external
`cdylib` plugins. It defines:

- descriptor and initialization function signatures
- host callbacks
- engine and module providers
- slices, buffers, values, scopes, and status codes

The latest ABI is exposed at the crate root of `mocha-plugin-abi`. Plugins that
need a fixed layout should import `mocha_plugin_abi::versions::v1`.

Versioning is expressed by the module path (`versions::v1`) and by exported
symbol names such as `mocha_plugin_init_v1`. Rust struct names inside a version
module do not carry a `V1` suffix; for example, use `MochaHostApi`, not
`MochaHostApiV1`.

Adding a new ABI usually means adding new exports such as
`mocha_plugin_descriptor_v2` and `mocha_plugin_init_v2`, then updating the host
loader to negotiate the supported version. Existing v1 symbols remain
available for v1 plugins.
