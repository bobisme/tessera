macro_rules! task_path {
    ($(#[$attribute:meta])*) => {
        /// A stable task identity: zero-based child ordinals from the root.
        $(#[$attribute])*
        #[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
        pub struct Path(Vec<u64>);

        impl Path {
            pub fn ordinals(&self) -> &[u64] {
                &self.0
            }

            pub(crate) fn child(&self, ordinal: u64) -> Option<Self> {
                if self.0.len() >= 64 {
                    return None;
                }
                let mut path = self.clone();
                path.0.push(ordinal);
                Some(path)
            }
        }

        impl fmt::Display for Path {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("root")?;
                for ordinal in &self.0 {
                    write!(f, "/{ordinal}")?;
                }
                Ok(())
            }
        }
    };
}
