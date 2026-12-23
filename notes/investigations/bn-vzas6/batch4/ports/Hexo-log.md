# BugsJS: Hexo, Karma, Bower

Examined in order. Stopped after 6 accepted; Hexo and Karma each reached the limit of 3.

| Bug | Function after the fix | Result |
|---|---|---|
| Hexo-1 | generateConsole | `effects`: writes files, uses the clock and the database |
| Hexo-2 | File.prototype.read, readSync | `effects`: reads files |
| Hexo-3 | isHomeHelper | accepted |
| Hexo-4 | PostAsset.path | accepted |
| Hexo-5 | isCurrentHelper | accepted (third for Hexo; 6 to 12 not examined) |
| Karma-1 | createErrorFormatter | `library`: reads source maps with `source-map` |
| Karma-2 | parseProxyConfig | `effects`: creates proxy servers and logs |
| Karma-3 | createErrorFormatter | `library`: `source-map` |
| Karma-4 | createErrorFormatter | `library`: `source-map` |
| Karma-5 | ProgressReporter | `effects`: state shared with its caller, writes to the terminal |
| Karma-6 | processArgs | `effects`: looks for files, prints, ends the process |
| Karma-7 | parseExitCode | accepted |
| Karma-8 | createErrorFormatter | `library`: `source-map` |
| Karma-9 | baseDirFromPattern | accepted |
| Karma-10 | createIgnore | `library`: matches globs with `minimatch` |
| Karma-11 | createPreprocessor | `effects`: reads files, calls plugins |
| Karma-12 | createPreprocessor, createKarmaMiddleware | `effects`: reads files, serves HTTP |
| Karma-13 | BaseBrowser | `effects`: starts processes |
| Karma-14 | Server.prototype._start | `effects`: runs a server |
| Karma-15 | List.prototype.files (the fix also changed web-server.js) | accepted (third for Karma; 16 to 22 not examined) |

Bower was not reached.

Counts: 20 examined, 6 accepted, 14 skipped: `effects` 9, `library` 5, `size` 0, `language` 0.
