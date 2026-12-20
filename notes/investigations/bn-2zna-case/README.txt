This directory is an investigation workspace. Read it with the investigation command,
not by opening files under state/ or cache/, which hold large JSON events and raw bytes:

On a fresh checkout, restore the empty working directories from here:

  mkdir -p state/{events,checkpoints,tmp,staging} cache local exports
  investigation --workspace . --case case-2l5 report check report.md \
    --draft-reason 'answer_not_reviewed=This small fixture comparison is a pilot without external review of the input selection.'

  investigation --workspace DIR brief
  investigation --workspace DIR onboard --format json

brief prints the handoff: the question, outcomes, cite lines for the evidence and open
questions. --level compact prints the shortest form; --format json prints the same as JSON.

DIR is the path to this directory, for example ./casework. Inside it, --workspace
can be omitted. state/ holds the canonical journal and retained bytes; cache/ holds
a disposable index. To let the workspace retain files from another directory, run
investigation init DIR --import-root SOURCE_DIR instead of editing investigation.toml.
