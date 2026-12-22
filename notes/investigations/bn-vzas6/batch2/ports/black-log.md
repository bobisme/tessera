# BugsInPy: black, PySnooper, ansible

| Bug | Function | Result |
| --- | --- | --- |
| black 1 | `reformat_many` | `effects`: process pool |
| black 2 | `generate_ignored_nodes` | `size`: about 115 lines with `container_of`, `list_comments`, `make_comment` and the new helpers |
| black 3 | `main` (an option declaration) | `effects`: command line and file check |
| black 4 | `EmptyLineTracker.maybe_empty_lines` | `size`: about 110 lines, plus the properties of `Line` |
| black 5 | `bracket_split_build_line` | `size`: needs `Line.append`, `BracketTracker` and `should_explode` |
| black 6 | `get_parser_configs` | accepted. About 55 lines of logic, plus the tables of versions and features |
| black 7 | `normalize_invisible_parens` | `size`: needs `maybe_make_parens_invisible_in_atom` and its helpers, and edits a shared tree |
| black 8 | `bracket_split_build_line` | `size`: as black 5 |
| black 9 | `get_grammars` | accepted |
| black 10 | `Driver._partially_consume_prefix` | accepted. Third for black, so 11 to 23 were not examined |
| PySnooper 1 | `get_source_from_frame`, `FileWriter.write` | `effects`: reads and writes files |
| PySnooper 2 | `Tracer`, `get_local_reprs` | `effects`: stack frames, threads and tracing |
| PySnooper 3 | `get_write_function` | `effects`: writes to files and streams |
| ansible 1 | `verify_collections` | `effects`: files and network |
| ansible 2 | `_Alpha` and `_Numeric` comparisons | accepted |
| ansible 3 | `parse_distribution_file_Debian` | `effects`: runs `dpkg` |
| ansible 4 | `CollectionSearch._load_collections` | `library`: needs Jinja templates |
| ansible 5 | `check_required_arguments` | accepted |
| ansible 6 | `CollectionRequirement._meets_requirements` | accepted, with the part of `LooseVersion` it needs. Third for ansible and sixth overall, so 7 to 18 were not examined |

Examined 19: 6 accepted, 7 `effects`, 5 `size`, 1 `library`, 0 `language`.
