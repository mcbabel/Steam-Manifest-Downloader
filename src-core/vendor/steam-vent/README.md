# Steam-Vent compatibility copy

This directory contains the runtime sources of [steam-vent 0.5.0](https://crates.io/crates/steam-vent/0.5.0), under the MIT license. The upstream Git revision is `1325a4a0235a22c3604ea943b4362148afc13276`. The published crate has SHA-256 `d9d416a5598309a8e526c4a5cc24ee1eaed712390f4a96ecc48db019a6ce1300`.

The upstream client pins protobuf 3.5.1 and uses rsa 0.9. This copy uses the MIT-licensed Aurelia protocol bindings 0.6.1 generated for protobuf 3.7.2 and the Aurelia crypto adapter 0.3.0 for rsa 0.10. The client still follows the original Steam-Vent connection and session APIs. The RSA public key parser uses the new integer type. Truncated message headers are rejected before decoding.

Only library sources and runtime dependencies are included. Upstream comments, examples, artwork and development tools are omitted. Restore a registry dependency once upstream supports the patched runtimes. Check both feature sets with `cargo test --workspace --locked` and `cargo test --workspace --locked --features embedded-ddm`.
