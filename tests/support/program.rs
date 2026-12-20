fn example(file: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join(file);
    tessera::modules::Project::load(path)
        .unwrap()
        .link()
        .unwrap()
        .source
}
