fn main() {
    // A layout that fails ends in a trap (`panic = "abort"`). The trap leaves the shadow stack
    // pointer where the failing call was, and the instance keeps that stack used. The JS wrapper
    // sets the pointer back after an error, so the module exports it (`wasm_exports`).
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("wasm32") {
        println!("cargo:rustc-link-arg-cdylib=--export=__stack_pointer");
    }
}
