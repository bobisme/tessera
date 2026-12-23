#!/usr/bin/python3 -IB
"""Stand in for `cc` and keep each link of a native program, to audit later.

Put a symlink named `cc` to this file first on PATH, make the directories DIR
and DIR-stage, set LINK_CAPTURE=DIR and run the native tests with a real
linker. Then

    TESSERA_LINK_AUDIT=DIR cargo nextest run ... --run-ignored all \
        -E 'test(captured_links_mean_the_same)'

compares each kept output with what the builtin linker makes of the same input.
"""
import hashlib, os, pathlib, shutil, subprocess, sys, tempfile

REAL, args = "/usr/bin/cc", sys.argv[1:]
objects = [pathlib.Path(a) for a in args if a.endswith(".o")]
named = {o.name: o for o in objects}
launcher = next((o for o in objects if o.name.endswith("launcher-v1.o")), None)
if not {"kernel.o", "metadata.o"} <= named.keys() or launcher is None:
    os.execv(REAL, [REAL, *args])
done = subprocess.run([REAL, *args]).returncode
if done == 0:
    keep = {"kernel.o": named["kernel.o"], "metadata.o": named["metadata.o"], "launcher.o": launcher,
            "linked": pathlib.Path(args[args.index("-o") + 1])}
    digest = {name: hashlib.sha256(path.read_bytes()).hexdigest() for name, path in keep.items()}
    root = pathlib.Path(os.environ["LINK_CAPTURE"])
    final = root / hashlib.sha256("".join(digest.values()).encode()).hexdigest()[:32]
    if not final.exists():
        # Tests run in parallel: only a complete directory gets its final name.
        # A second copy of the same link stays in the staging directory.
        staging = root.with_name(root.name + "-stage")
        stage = pathlib.Path(tempfile.mkdtemp(dir=staging))
        for name, path in keep.items():
            shutil.copyfile(path, stage / name)
        shared = staging / digest["launcher.o"]  # All programs have the same few.
        try:
            os.link(stage / "launcher.o", shared)
        except FileExistsError:
            os.unlink(stage / "launcher.o")
            os.link(shared, stage / "launcher.o")
        (stage / "launcher").write_text(launcher.name)
        try:
            os.rename(stage, final)
        except OSError:
            pass
sys.exit(done)
