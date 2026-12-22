# BugsInPy: thefuck, httpie, black

Examined 10 bugs: 6 accepted, 4 skipped as `effects`. The walk stopped at 6 accepted, so no black bug was examined.

| Bug | Function | Decision |
|---|---|---|
| thefuck 1 | `get_new_command` (pip_unknown_command) | accepted |
| thefuck 2 | `get_all_executables` | `effects`: reads PATH and lists directories |
| thefuck 3 | `Fish.info` | `effects`: runs `fish --version` |
| thefuck 4 | `_get_aliases` (fish) | `effects`: runs `fish -ic alias` |
| thefuck 5 | `match` (git_push) | accepted, without git alias expansion |
| thefuck 6 | `get_new_command` (git_branch_exists) | accepted; the fix also changed `match`, not ported |
| httpie 1 | `get_unique_filename` with `trim_filename` | accepted, with the length limit as a parameter |
| httpie 2 | `get_response` | `effects`: sends an HTTP request |
| httpie 3 | `Session.update_headers` | accepted |
| httpie 4 | `HTTPRequest.headers` | accepted |

httpie 5 was not examined: 3 bugs from httpie were already accepted.

## Runs that no test covers

Each answer was compared with the original by reading it.

| Port | Input | Answer |
|---|---|---|
| thefuck-1 | an empty name first, then `instatl`; script `sudo pip instatl a instatl b` | `sudo pip install a instatl b` |
| thefuck-5 | `hub push` with the upstream hint | `true` |
| thefuck-6 | a second output line where `' already exists.` occurs twice | takes the text up to the last match |
| httpie-1 | `archive.tar.gz`, two names taken, limit 10 | `archi.gz-2` |
| httpie-3 | `Contentx`, `User-Agent: HTTPie/`, `user-agent: HTTPie/`, an unset header, an empty value | stores `Contentx`, `user-agent` and the empty value |
| httpie-4 | `http://a@b@h.org`, header value with a final space | Host `h.org`; the space stays because it is not at the end of the text |

## Not following the brief

`tessera primitives` was run once, while looking for a membership function. It is not among the allowed commands.
