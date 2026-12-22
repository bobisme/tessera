# tstat

Summarize benchmark results in a CSV file, or compare two files. The files need a
header, a column to group by and a column of numbers.

From the repository root:

```sh
tessera run examples/packages/tstat --args --stdout \
  --fs-root=examples --read=runs.csv -- \
  summary runs.csv --by bench --value ms
```

`summary` prints one line per group: count, mean, median, standard deviation,
minimum and maximum. The standard deviation divides by the count, not the count
minus one.

`compare BEFORE AFTER` prints both medians and the change as a percentage of the
first. A group found in only one file is listed with the status `only before` or
`only after`. Grant both files with `--read`.

Both print CSV, ordered by group. A problem in a file stops the program with exit
status 1 and a message such as
`runs.csv, row 2, column ms: expected a number, found 'fast'`. Rows are counted
from 1 after the header.

To build a standalone program, which takes the same options:

```sh
tessera build examples/packages/tstat -o tstat
./tstat --args --stdout --fs-root=examples --read=runs.csv -- \
  summary runs.csv --by bench --value ms
```

`tessera run` adds its own `⟨result: Ok(())⟩` line after the table, as does the built program
(`bn-3k7a`).

`tessera bench examples/packages/tstat` times reading and summarizing 4,096 rows.

| Module | Contents |
|---|---|
| [main](src/main.tes) | File and terminal access |
| [arguments](src/arguments.tes) | The command line |
| [measurements](src/measurements.tes) | Rows of a CSV file |
| [summary](src/summary.tes) | Statistics |
| [report](src/report.tes), [errors](src/errors.tes) | Output and messages |
