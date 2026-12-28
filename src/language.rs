//! Which form of the language a text is written in. Every reader of a program asks
//! for it, so that nobody takes one form for the other: the next form is built
//! beside this one (bn-3lzjl).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    /// What every program is written in now.
    Today,
}

impl Language {
    /// The language of a file, by the edition of its package.
    pub fn of(_edition: &str) -> Self {
        Self::Today
    }
}
