fn main() {
    println!("cargo:rerun-if-changed=assets/photodex.rc");
    println!("cargo:rerun-if-changed=assets/photodex.ico");
    // GPUI prend l'icône de la fenêtre dans la ressource n° 1 de l'exe.
    #[cfg(windows)]
    embed_resource::compile("assets/photodex.rc", embed_resource::NONE).manifest_required().unwrap();
}
