# BugsInPy: tqdm, cookiecutter, scrapy

14 bugs examined, 8 accepted. Stopped at scrapy-1, the eighth. black and luigi were not reached.

| Bug | Decision | Reason or function |
|---|---|---|
| tqdm-1 | accepted | `tenumerate` |
| tqdm-2 | accepted | `disp_trim`. The other half of the fix, in `format_meter`, is over the size limit and is not ported. |
| tqdm-3 | accepted | `tqdm.__bool__` |
| tqdm-4 | skipped | Too large: `format_meter` with its helpers is well over 80 lines without its docstring. |
| tqdm-5 | skipped | Too large: the fix moves lines within `tqdm.__init__`, which is well over 80 lines and mostly sets up output. |
| tqdm-6 | accepted | `tqdm.__len__` |
| tqdm-7 | accepted | `RE_SHLEX` and the option parsing in `main` |
| tqdm-8 | skipped | Too large: `format_meter` with its helpers is over 80 lines without its docstring. |
| tqdm-9 | accepted | `format_sizeof`. The same commit's change to `__len__` is a separate function and is not ported. |
| cookiecutter-1 | skipped | Not pure: the fix sets the encoding used to open a file. |
| cookiecutter-2 | accepted | `find_hook` and `run_hook` |
| cookiecutter-3 | skipped | Not pure: the fix passes an option to an interactive `click` prompt. |
| cookiecutter-4 | skipped | Not pure: the fix changes how the exit status of a hook process is reported, and deletes the generated directory. |
| scrapy-1 | accepted | `OffsiteMiddleware.get_host_regex` |
