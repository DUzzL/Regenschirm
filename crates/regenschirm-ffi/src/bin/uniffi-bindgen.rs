//! UniFFI bindgen CLI entry point.
//!
//! Generates the Kotlin bindings consumed by the Android and Wear OS modules
//! (see `android/`); build it with the same feature set as the library.

fn main() {
    uniffi::uniffi_bindgen_main()
}
