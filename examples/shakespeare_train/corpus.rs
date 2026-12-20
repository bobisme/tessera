use super::{Result, model::Batch};
use serde::{Deserialize, de::DeserializeOwned};
use std::{fs::File, path::Path};
use tessera::{
    ExecutionFailure,
    composite::Program,
    modules::{DirectoryProvider, EffectBindings, EffectGrants, Linked, Project},
    random::Key,
};

pub(super) const EDITION: &str = "86c4e6aa9db7c042ec79f339dcb96d42b0075e16b8fc2e86bf0ca57e2dc565ed";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Corpus {
    pub alphabet: String,
    pub train: Vec<usize>,
    pub validation: Vec<usize>,
}

pub(super) struct CorpusProgram {
    load_verified_corpus: Linked,
    encode_prompt: Program,
    batch_at: Program,
}

impl CorpusProgram {
    pub(super) fn new() -> Result<Self> {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/shakespeare.tes");
        let project = Project::load(source)?;
        let program = |entry| {
            let linked = project.link_entry(Some(entry), false)?;
            linked.composite_program()
        };
        Ok(Self {
            load_verified_corpus: project.link_entry(Some("loadVerifiedCorpus"), false)?,
            encode_prompt: program("encodePrompt")?,
            batch_at: program("batchAt")?,
        })
    }

    pub(super) fn load(&self, path: &Path) -> Result<Corpus> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("expected a named corpus file")?;
        let mut provider = DirectoryProvider::new(File::open(parent)?)?;
        let grants = EffectGrants::default().read(name);
        let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
        let plan = self
            .load_verified_corpus
            .ordered_plan()?
            .ok_or("missing ordered corpus entry")?;
        decode(plan.run_json_entry(&serde_json::to_string(&(name,))?, &mut bindings))
    }

    pub(super) fn encode_prompt(&self, alphabet: &str, prompt: &str) -> Result<Vec<usize>> {
        run(
            &self.encode_prompt,
            &serde_json::to_string(&(alphabet, prompt))?,
        )
    }

    pub(super) fn windows(&self, train: Vec<usize>, key: &Key) -> Result<Windows<'_>> {
        let mut arguments = serde_json::to_string(&(train, key))?;
        arguments.pop(); // Replace the closing JSON delimiter with the absolute step.
        arguments.push(',');
        let prefix_len = arguments.len();
        Ok(Windows {
            batch_at: &self.batch_at,
            arguments,
            prefix_len,
        })
    }
}

pub(super) struct Windows<'a> {
    batch_at: &'a Program,
    arguments: String,
    prefix_len: usize,
}

impl Windows<'_> {
    pub(super) fn batch(&mut self, step: i32) -> Result<Batch> {
        use std::fmt::Write;
        self.arguments.truncate(self.prefix_len);
        write!(&mut self.arguments, "{step}]")?;
        run(self.batch_at, &self.arguments)
    }
}

fn run<T: DeserializeOwned>(program: &Program, arguments: &str) -> Result<T> {
    decode(program.run_scalar_json_entry(arguments))
}

fn decode<T: DeserializeOwned>(
    result: std::result::Result<(serde_json::Value, Vec<String>), ExecutionFailure>,
) -> Result<T> {
    let (value, warnings) = result?;
    for warning in warnings {
        eprintln!("{warning}");
    }
    Ok(serde_json::from_value(value)?)
}
