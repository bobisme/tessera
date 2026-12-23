"""Time builds of tstat against the Rust baseline, on one core.

    python3 run.py --rust RUST --tessera NAME=BINARY ... [--rows N] [--runs N]

Each round runs every program once, in a random order. The tables must be
identical. Prints the median CPU seconds (user and system, which other jobs on
the machine disturb less than elapsed time), their range, peak memory and the
median as a multiple of the Rust version's.
"""
import argparse, os, pathlib, random, resource, statistics, subprocess, tempfile

COLUMNS = ["--by", "bench", "--value", "ms"]
RESULT = b"\xe2\x9f\xa8result: Ok(())\xe2\x9f\xa9\n"


def plain(rng, row):
    return f"g{row % 50},{rng.random() * 100:.3f}\n"


def quoted(rng, row):
    return f'"g ""{row % 50}"", x","{rng.random() * 100:.3f}"\n'


def simple(rng, row):
    return f'"g{row % 50}","{rng.random() * 100:.3f}","ok"\n'


def comma(rng, row):
    return f'g{row % 50},{rng.random() * 100:.3f},"first, then"\n'


def wide(rng, row):
    rest = ",".join(str(rng.randrange(10**6)) for _ in range(10))
    return f"g{row % 50},{rng.random() * 100:.3f},{rest}\n"


def groups(rng, row):
    return f"group-{rng.randrange(100_000)},{rng.random() * 100:.3f}\n"


SHAPES = {"plain": plain, "quoted": quoted, "simple": simple, "comma": comma, "wide": wide, "groups": groups}


def generate(path, shape, rows):
    rng = random.Random(1)
    extra = "".join(f",c{i}" for i in range({wide: 10, simple: 1, comma: 1}.get(shape, 0)))
    with open(path, "w") as file:
        file.write(f"bench,ms{extra}\n")
        file.writelines(shape(rng, row) for row in range(rows))


def run(command, root):
    """CPU seconds and output of one run."""
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    done = subprocess.run(command, cwd=root, stdout=subprocess.PIPE, check=True)
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    return after.ru_utime - before.ru_utime + after.ru_stime - before.ru_stime, done.stdout


def peak(command, root):
    """Peak MB. A child of Python itself would start with Python's peak."""
    timed = ["/usr/bin/time", "-f", "%M", *command]
    done = subprocess.run(timed, cwd=root, capture_output=True, check=True)
    return int(done.stderr.split()[-1]) / 1024


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--rust", required=True, type=pathlib.Path)
    parser.add_argument("--tessera", action="append", required=True, metavar="NAME=BINARY")
    parser.add_argument("--rows", type=int, default=400_000)
    parser.add_argument("--shapes", nargs="+", choices=SHAPES, default=list(SHAPES))
    parser.add_argument("--runs", type=int, default=15)
    parser.add_argument("--core", type=int, default=2)
    options = parser.parse_args()
    os.sched_setaffinity(0, {options.core})
    programs = {"rust": [str(options.rust.resolve())]}
    print("| File | Program | Median CPU s | Range | Memory MB | Times Rust |\n|---|---|---|---|---|---|")
    with tempfile.TemporaryDirectory() as root:
        for item in options.tessera:
            name, binary = item.split("=", 1)
            grants = ["--args", "--stdout", f"--fs-root={root}", "--read=runs.csv", "--"]
            programs[name] = [str(pathlib.Path(binary).resolve()), *grants]
        for shape, row in ((name, SHAPES[name]) for name in options.shapes):
            path = pathlib.Path(root, "runs.csv")
            generate(path, row, options.rows)
            size = path.stat().st_size / 1e6
            taken = {name: [] for name in programs}
            commands = {name: [*words, "summary", "runs.csv", *COLUMNS] for name, words in programs.items()}
            tables = set()
            order = random.Random(2)
            for _ in range(options.runs):
                for name in order.sample(sorted(programs), len(programs)):
                    seconds, output = run(commands[name], root)
                    taken[name].append(seconds)
                    tables.add(output.removesuffix(RESULT))
            assert len(tables) == 1, f"{shape}: the tables differ"
            base = statistics.median(taken["rust"])
            for name, times in taken.items():
                middle = statistics.median(times)
                print(f"| {shape}, {size:.1f} MB | {name} | {middle:.4f} | {min(times):.4f} to {max(times):.4f} "
                      f"| {peak(commands[name], root):.1f} | {middle / base:.1f} |")


main()
