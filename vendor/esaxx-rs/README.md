# esaxx-rs, patched

A copy of [esaxx-rs](https://github.com/Narsil/esaxx-rs) 0.1.10 (Apache-2.0,
see LICENSE), used through `[patch.crates-io]` in the workspace's Cargo.toml.
It comes in with `tokenizers`, which `gline-rs` (the entity model) needs.

The one change is in `build.rs`: on Windows (MSVC) its C++ is built against the
dynamic C runtime. Upstream always asks for the static one, and then the app
does not link, because ONNX Runtime's prebuilt library uses the dynamic one
(`LNK2038: mismatch detected for 'RuntimeLibrary'`). `src/` is unchanged.

Drop this folder and the patch once upstream stops forcing the static runtime.
