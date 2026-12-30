fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    println!("cargo:rustc-link-arg=-T{dir}/linker.ld");
    println!("cargo:rerun-if-changed=linker.ld");
    println!("cargo:rerun-if-changed=../userland/target/x86_64-unknown-none/release/terminal");
    println!("cargo:rerun-if-changed=../userland/target/x86_64-unknown-none/release/distant");
    println!("cargo:rerun-if-changed=../userland/target/x86_64-unknown-none/release/bureau");
    println!("cargo:rerun-if-changed=../userland/target/x86_64-unknown-none/release/fterminal");
    println!("cargo:rerun-if-changed=../userland/target/x86_64-unknown-none/release/moniteur");
    println!("cargo:rerun-if-changed=../userland/target/x86_64-unknown-none/release/ssh");
    println!("cargo:rerun-if-changed=../navigateur/target/x86_64-unknown-none/release/navigateur");
    println!("cargo:rerun-if-changed=../userland/target/x86_64-unknown-none/release/notes");
    println!("cargo:rerun-if-changed=../userland/target/x86_64-unknown-none/release/calculatrice");
    println!("cargo:rerun-if-changed=../moteur-js/target/x86_64-ros-js/release/moteur-js");
}
