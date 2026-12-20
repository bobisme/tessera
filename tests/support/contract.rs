// Exercise the actual module frontend even in tests of the lower-level
// inference APIs, which consume normalized predicates.
macro_rules! contract {
    ($file:literal) => {{
        static HEADER: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        HEADER
            .get_or_init(|| {
                let module = tessera::modules::parse($file, include_str!($file)).unwrap();
                module.select_spec(None, true).unwrap().header().unwrap() + "\n"
            })
            .as_str()
    }};
}
