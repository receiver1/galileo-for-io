//! Вкладывает иконку в exe. На других системах ничего не делает.

fn main() {
    println!("cargo:rerun-if-changed=assets/galileo.ico");
    embed_resource::compile("assets/galileo.rc", embed_resource::NONE)
        .manifest_optional()
        .unwrap();
}
