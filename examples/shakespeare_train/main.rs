//! Offline Tiny Shakespeare training with the checked Tessera CPU runtime.
mod corpus;
mod model;

#[cfg(test)]
mod tests;

use corpus::{Corpus, CorpusProgram, EDITION};
use model::{Checkpoint, Model, OPTIMIZER, Recipe, Shape};
use std::{
    fs::File,
    io::{BufReader, BufWriter, Write},
    path::{Path, PathBuf},
};
use tessera::random::Key;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const USAGE: &str = "\
Usage: shakespeare_train --corpus FILE [--steps N] [--seed N] [--resume FILE]
                         [--save FILE] [--prompt TEXT] [--generate N] [--temperature X]

Defaults: 1 additional step, seed 9001, prompt \"ROMEO:\\n\", 32 generated runes,
temperature 0.8. The pinned corpus must already be present on disk.";

struct Options {
    corpus: PathBuf,
    steps: i32,
    seed: u64,
    resume: Option<PathBuf>,
    save: Option<PathBuf>,
    prompt: String,
    generate: usize,
    temperature: f64,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Option<Self>> {
        let mut options = Self {
            corpus: PathBuf::new(),
            steps: 1,
            seed: 9001,
            resume: None,
            save: None,
            prompt: "ROMEO:\n".into(),
            generate: 32,
            temperature: 0.8,
        };
        while let Some(flag) = args.next() {
            if flag == "--help" || flag == "-h" {
                return Ok(None);
            }
            let value = || format!("missing value for {flag}");
            match flag.as_str() {
                "--corpus" => options.corpus = args.next().ok_or_else(value)?.into(),
                "--steps" => options.steps = args.next().ok_or_else(value)?.parse()?,
                "--seed" => options.seed = args.next().ok_or_else(value)?.parse()?,
                "--resume" => options.resume = Some(args.next().ok_or_else(value)?.into()),
                "--save" => options.save = Some(args.next().ok_or_else(value)?.into()),
                "--prompt" => options.prompt = args.next().ok_or_else(value)?,
                "--generate" => options.generate = args.next().ok_or_else(value)?.parse()?,
                "--temperature" => options.temperature = args.next().ok_or_else(value)?.parse()?,
                _ => return Err(format!("unknown option {flag}").into()),
            }
        }
        if options.corpus.as_os_str().is_empty() {
            return Err("--corpus is required".into());
        }
        if options.steps < 0 {
            return Err("--steps must be nonnegative".into());
        }
        if !options.temperature.is_finite() || options.temperature <= 0. {
            return Err("--temperature must be finite and positive".into());
        }
        Ok(Some(options))
    }
}

fn save(path: &Path, checkpoint: &Checkpoint) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    {
        let mut writer = BufWriter::new(temp.as_file_mut());
        serde_json::to_writer(&mut writer, checkpoint)?;
        writer.write_all(b"\n")?;
        writer.flush()?;
    }
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}

fn run(options: Options) -> Result<()> {
    let corpus_program = CorpusProgram::new()?;
    let Corpus {
        alphabet,
        train,
        validation,
    } = corpus_program.load(&options.corpus)?;
    let prompt = corpus_program.encode_prompt(&alphabet, &options.prompt)?;
    let alphabet_runes: Vec<_> = alphabet.chars().collect();
    let root = Key::new(options.seed);
    let shape = Shape::standard(alphabet_runes.len());
    let model = Model::new(shape)?;
    let group = model.loss.group_inputs(&model.schema())?;
    let gradients = group.gradients("result", &[&["weights"]])?;
    let mut optimizer = gradients.adamw_f32_views(&model.initial(&root)?, OPTIMIZER)?;
    let recipe = Recipe::new(EDITION, &alphabet, shape, train.len(), &root);
    if let Some(path) = options.resume {
        let checkpoint: Checkpoint = serde_json::from_reader(BufReader::new(File::open(path)?))?;
        checkpoint.restore(&recipe, &mut optimizer)?;
    }
    let start = optimizer.step_count();
    let end = start
        .checked_add(options.steps)
        .ok_or("training step range exceeds AdamW step limit")?;
    println!(
        "tensors={} parameters={} vocabulary={} train={} validation={}",
        optimizer.weight_views().len(),
        optimizer.weight_views().map(|v| v.len()).sum::<usize>(),
        shape.vocabulary,
        train.len(),
        validation.len(),
    );
    let mut windows = corpus_program.windows(train, &root)?;
    for step in start..end {
        let batch = windows.batch(step)?;
        let loss = optimizer.step(&batch.inputs()?)?;
        println!(
            "step={} offsets={:?} loss={loss:.5}",
            step + 1,
            batch.offsets
        );
    }
    let metrics = model.validate(&optimizer, &validation)?;
    println!(
        "step={end} predictions={} nats={:.5} perplexity={:.4}",
        metrics.predictions, metrics.nats, metrics.perplexity
    );
    if let Some(path) = options.save {
        save(&path, &Checkpoint::capture(recipe, &optimizer))?;
    }
    let generated = model.generate(
        &optimizer,
        &root,
        &prompt,
        options.generate,
        options.temperature,
    )?;
    let text: String = generated.into_iter().map(|id| alphabet_runes[id]).collect();
    println!("{text}");
    Ok(())
}

fn main() -> std::process::ExitCode {
    match Options::parse(std::env::args().skip(1)) {
        Ok(None) => {
            println!("{USAGE}");
            std::process::ExitCode::SUCCESS
        }
        result => match result.and_then(|options| run(options.expect("parsed options"))) {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error}");
                std::process::ExitCode::FAILURE
            }
        },
    }
}
