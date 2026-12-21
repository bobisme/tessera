This directory is an investigation workspace. Read it with the investigation command,
not by opening files under state/ or cache/, which hold large JSON events and raw bytes:

  investigation --workspace DIR brief
  investigation --workspace DIR onboard --format json

Check the report after a fresh checkout from this directory in Bash:

  mkdir -p cache local exports state/{events,checkpoints,tmp,staging,locks}
  touch state/locks/commit.lock state/cases/case-llo/commit.lock
  investigation --workspace . --case case-llo report check report.md

brief prints the handoff: the question, outcomes, cite lines for the evidence and open
questions. --level compact prints the shortest form; --format json prints the same as JSON.

DIR is the path to this directory, for example ./casework. Inside it, --workspace
can be omitted. state/ holds the canonical journal and retained bytes; cache/ holds
a disposable index. To let the workspace retain files from another directory, run
investigation init DIR --import-root SOURCE_DIR instead of editing investigation.toml.
