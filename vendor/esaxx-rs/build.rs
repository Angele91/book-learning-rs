// Changed from esaxx-rs 0.1.10: on Windows (MSVC) the C++ is built against
// the dynamic C runtime, as ONNX Runtime's prebuilt library is; upstream
// always asks for the static one, and the two cannot be linked together.
#[cfg(feature = "cpp")]
fn main() {
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    let macos = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos");
    let mut build = cc::Build::new();
    build.cpp(true).flag("-std=c++11").static_crt(!msvc).file("src/esaxx.cpp").include("src");
    if macos {
        build.flag("-stdlib=libc++");
    }
    build.compile("esaxx");
}

#[cfg(not(feature = "cpp"))]
fn main() {}
