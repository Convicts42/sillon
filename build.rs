fn main() {
    slint_build::compile("ui/app.slint").expect("compilation de l'interface Slint");

    // Icône et informations de version de l'exécutable (Explorateur, Gestionnaire des tâches).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/brand/sillon.ico")
            .set("ProductName", "Sillon")
            .set("FileDescription", "Sillon")
            .set("LegalCopyright", "Projet indépendant, ni affilié à Spotify ni approuvé par Spotify.");
        res.compile().expect("ressources Windows (icône)");
    }
    println!("cargo:rerun-if-changed=assets/brand/sillon.ico");
}
