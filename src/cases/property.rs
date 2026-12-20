use super::{Classification, MAX_CASE_BYTES, SourceIdentity, is_snapshot};
use crate::{
    modules::{NativeSuite, Project, TestCaseId, TestDeclarationId},
    testing::{
        Program,
        property::{self, BOUNDS, Bounds, Generators, Identity, Input, Sampler, Search, Version},
    },
};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The caller must explicitly authorize the native suite's loaded sources
/// (including dependencies), their metadata and generated inputs as public.
pub struct PublicPropertySource {
    suite: NativeSuite,
    identity: SourceIdentity,
}

impl PublicPropertySource {
    pub fn load(path: impl AsRef<Path>) -> Result<Self, String> {
        let suite = Project::public_tests(path.as_ref())?;
        let project = &suite.project;
        let identity = SourceIdentity {
            edition: project.workspace.packages[&project.workspace.root]
                .edition
                .clone(),
            snapshot: project.native_source_snapshot().to_hex().to_string(),
        };
        Ok(Self { suite, identity })
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Generator {
    version: Version,
    seed: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Provenance {
    Original { draw: u32 },
    Minimized { draw: u32, original_input: Input },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropertyCase {
    kind: Kind,
    schema_version: u32,
    classification: Classification,
    source: SourceIdentity,
    entry: TestCaseId,
    generator: Generator,
    bounds: Bounds,
    input: Input,
    provenance: Provenance,
    expected_failure: Identity,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    NativeProperty,
}

impl PropertyCase {
    const SCHEMA_VERSION: u32 = 2;
    /// Record the first reproducible failure in canonical native suite order.
    pub fn generate(source: &PublicPropertySource, seed: u64) -> Result<Self, String> {
        let project = &source.suite.project;
        let mut supported = 0;
        let mut incomplete = 0;
        for entry in &source.suite.cases {
            if !matches!(entry.id.declaration, TestDeclarationId::Property(_)) {
                continue;
            }
            let Some(generators) = Generators::from_test(project.native_declaration(entry)) else {
                incomplete += 1;
                continue;
            };
            supported += 1;
            let Ok((_, program)) = project.compile_native(entry, Some(&generators)) else {
                incomplete += 1;
                continue;
            };
            let (_, outcome) = property::search(&program, &Sampler::new(seed, &generators));
            match outcome {
                Search::Failed(example) => {
                    return Ok(Self {
                        kind: Kind::NativeProperty,
                        schema_version: Self::SCHEMA_VERSION,
                        classification: Classification::Public,
                        source: source.identity.clone(),
                        entry: entry.id.clone(),
                        generator: Generator {
                            version: Version::V1,
                            seed,
                        },
                        bounds: BOUNDS,
                        input: example.input,
                        provenance: Provenance::Original { draw: example.draw },
                        expected_failure: example.failure,
                    });
                }
                Search::Passed => {}
                Search::Inconclusive(_) => incomplete += 1,
            }
        }
        if incomplete > 0 {
            return Err(format!(
                "no recordable failure; {incomplete} properties did not complete"
            ));
        }
        if supported == 0 {
            return Err("no native properties found".into());
        }
        Err("no property failure found; search is bounded".into())
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_CASE_BYTES {
            return Err("case exceeds the size limit".into());
        }
        let case: Self =
            serde_json::from_slice(bytes).map_err(|_| "invalid public property case schema")?;
        case.validate()?;
        Ok(case)
    }

    pub fn to_json(&self) -> Result<String, String> {
        self.validate()?;
        serde_json::to_string_pretty(self)
            .map_err(|_| "could not encode public property case".into())
    }

    pub fn replay(&self, source: &PublicPropertySource) -> Result<(), String> {
        self.replay_program(source).map(|_| ())
    }

    pub fn shrink(mut self, source: &PublicPropertySource) -> Result<Self, String> {
        let program = self.replay_program(source)?;
        let reduced = property::shrink(&program, &self.input, &self.expected_failure);
        if reduced == self.input {
            return Err("no smaller property case found within the shrink budget".into());
        }
        let previous = std::mem::replace(&mut self.input, reduced);
        if let Provenance::Original { draw } = self.provenance {
            self.provenance = Provenance::Minimized {
                draw,
                original_input: previous,
            };
        }
        Ok(self)
    }

    pub fn is_minimized(&self) -> bool {
        matches!(self.provenance, Provenance::Minimized { .. })
    }

    fn validate(&self) -> Result<(), String> {
        if self.schema_version != Self::SCHEMA_VERSION {
            return Err("unsupported property case schema version".into());
        }
        if self.source.edition != crate::modules::EDITION || !is_snapshot(&self.source.snapshot) {
            return Err("invalid property case source identity".into());
        }
        if self.bounds != BOUNDS {
            return Err("unsupported property case bounds".into());
        }
        if !matches!(self.entry.declaration, TestDeclarationId::Property(_))
            || self.entry.row.is_some()
        {
            return Err("invalid property case entry".into());
        }
        let (draw, original) = self.original();
        if !self.bounds.contains_draw(draw)
            || !original.bounded(self.bounds)
            || !self.input.bounded(self.bounds)
            || self.is_minimized() && !self.input.simpler_than(original)
        {
            return Err("invalid property case input or provenance".into());
        }
        Ok(())
    }

    fn original(&self) -> (u32, &Input) {
        match &self.provenance {
            Provenance::Original { draw } => (*draw, &self.input),
            Provenance::Minimized {
                draw,
                original_input,
            } => (*draw, original_input),
        }
    }

    fn replay_program(&self, source: &PublicPropertySource) -> Result<Program, String> {
        self.validate()?;
        if self.source != source.identity {
            return Err("property case source snapshot does not match".into());
        }
        let entry = source
            .suite
            .cases
            .iter()
            .find(|case| case.id == self.entry)
            .ok_or("property case entry does not match")?;
        let project = &source.suite.project;
        let generators = Generators::from_test(project.native_declaration(entry))
            .ok_or("unsupported property generators")?;
        let (_, program) = project.compile_native(entry, Some(&generators))?;
        let (draw, original) = self.original();
        if Sampler::new(self.generator.seed, &generators).draw(draw)? != *original {
            return Err("property case original input does not match its generator draw".into());
        }
        if !self.expected_failure.reproduces(&program, original) {
            return Err("original property failure did not reproduce".into());
        }
        if self.is_minimized() && !self.expected_failure.reproduces(&program, &self.input) {
            return Err("minimized property failure did not reproduce".into());
        }
        Ok(program)
    }
}
