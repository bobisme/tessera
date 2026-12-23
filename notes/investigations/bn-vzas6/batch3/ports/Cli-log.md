# Cli and Csv, from Defects4J

Active bugs in ascending order. Nine examined, six accepted; stopped at six.

| Bug | Function | Decision |
|---|---|---|
| Cli 1 | CommandLine.resolveOption and its callers | accepted |
| Cli 2 | PosixParser.burstToken | accepted |
| Cli 3 | TypeHandler.createNumber | accepted; it also prints a message on failure, which the port leaves out |
| Csv 1 | ExtendedBufferedReader.read | skipped, `effects`: reads and counts lines on a shared reader |
| Csv 2 | CSVRecord.get(String) | accepted |
| Csv 3 | Lexer.readEscape | skipped, `effects`: reads the next character from the lexer's reader |
| Csv 4 | CSVParser.getHeaderMap | accepted |
| Csv 5 | CSVPrinter.println | skipped, `effects`: writes to the caller's output |
| Csv 6 | CSVRecord.putIn | accepted |

Cli stopped after bug 3, with three accepted.

Skips: `effects` 3, `size` 0, `library` 0, `language` 0.
