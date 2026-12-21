use memchr::memmem::Finder;

pub struct Markers {
    finders: Vec<Finder<'static>>,
    initials: Option<[u8; 3]>,
    shortest: usize,
}

impl Markers {
    pub fn new(needles: &[&str]) -> Self {
        assert!(matches!(needles.len(), 1..=3));
        let first = |i: usize| needles[i].as_bytes().first().copied().unwrap_or_default();
        Self {
            finders: needles
                .iter()
                .map(|s| Finder::new(s).into_owned())
                .collect(),
            initials: (needles.len() > 1).then(|| [first(0), first(1), first(needles.len() - 1)]),
            shortest: needles.iter().map(|s| s.len()).min().unwrap(),
        }
    }
    pub fn is_single(&self) -> bool {
        self.initials.is_none()
    }

    // All matches are existential,
    // so neither the order of the needles nor the first span is observable.
    pub fn contains(&self, line: &[u8]) -> bool {
        if self.is_single() {
            return self.finders[0].find(line).is_some();
        }
        if self.shortest == 0 {
            return true;
        }
        if line.len() < self.shortest {
            return false;
        }
        // Discard only starts that cannot match any literal. At the first
        // candidate switch to prepared searches, bounding work on frequent
        // initials and preserving overlaps with a rejected candidate.
        let [a, b, c] = self.initials.expect("multiple literals");
        let Some(at) = memchr::memchr3(a, b, c, &line[..=line.len() - self.shortest]) else {
            return false;
        };
        self.finders.iter().any(|f| f.find(&line[at..]).is_some())
    }
}

#[test]
fn scan_agrees_with_literal_or() {
    for a in ["", "a", "aa", "λ", "λa", "💡", "e\u{301}"] {
        for b in ["λ", "ab", "aaaaab", "💡λ", ""] {
            for needles in [&[a][..], &[a, b][..], &[a, b, "ba"][..]] {
                let markers = Markers::new(needles);
                for s in [
                    "",
                    "a",
                    "aaaaaaaaab",
                    "λ",
                    "aλa",
                    "💡λ",
                    "e\u{301}",
                    "文ba",
                    "文💡",
                ] {
                    assert_eq!(
                        markers.contains(s.as_bytes()),
                        needles.iter().any(|n| s.contains(n))
                    );
                }
            }
        }
    }
}
