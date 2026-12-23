//! Sous Windows, inscrit l'icône et les informations de version dans l'exe.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/solarsound-exe.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("assets/solarsound-exe.ico")
        .set("ProductName", "SolarSound")
        .set("FileDescription", "SolarSound — lecteur audio et vidéo 5.1");
    if let Err(error) = resource.compile() {
        panic!("impossible d'ajouter l'icône à l'exécutable : {error}");
    }
}
