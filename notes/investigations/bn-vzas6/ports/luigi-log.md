# BugsInPy: luigi, sanic, matplotlib

30 examined, 6 accepted. Stopped at the limit of 6. Luigi stopped at bug 10, its third accepted.
Line counts leave out docstrings, comments and blank lines.

| Bug | Function | Result |
|---|---|---|
| luigi 1 | MetricsHandler.get | effects: HTTP handler |
| luigi 2 | BeamDataflowJobTask.get_target_path | accepted |
| luigi 3 | TupleParameter.parse | library: ast.literal_eval, a parser for Python literals |
| luigi 4 | S3CopyToTable.copy | effects: runs SQL on a cursor |
| luigi 5 | inherits.__call__, requires.__call__ | effects: adds methods to the caller's class |
| luigi 6 | _recursively_freeze | language: recursion, see luigi-6/attempt.tes |
| luigi 7 | Scheduler.add_task | size: 86 lines before helpers; also changes the scheduler |
| luigi 8 | S3CopyToTable.does_table_exist | effects: database query |
| luigi 9 | _partition_tasks | accepted; the fix also changed a recursive function and a long one |
| luigi 10 | Worker.get_pending_tasks | accepted |
| sanic 1 | Sanic.register_named_middleware | accepted |
| sanic 2 | AsyncioServer.start_serving, serve_forever | effects: network server |
| sanic 3 | Sanic.url_for | size: 83 lines before the router and regular expressions |
| sanic 4 | Request.url_for | size: calls Sanic.url_for (78 lines) and the forwarded-header parsers |
| sanic 5 | LOGGING_CONFIG_DEFAULTS | effects: logging setup, and no function changed |
| matplotlib 1 | _get_renderer, print_figure, tight_layout | effects: drawing |
| matplotlib 2 | Axes.scatter | size: 70 lines plus an 81-line helper |
| matplotlib 3 | MarkerStyle._recache | size: calls any of the marker functions in a 561-line class |
| matplotlib 4 | Axes.hlines, vlines | effects: adds to the plot |
| matplotlib 5 | Axes.scatter | size: 71 lines before helpers |
| matplotlib 6 | Axes._parse_scatter_color_args | size: 80 lines plus the color parser |
| matplotlib 7 | LightSource.shade_rgb | size: about 160 lines with hillshade, blending and HSV conversion |
| matplotlib 8 | Axes.set_xlim, set_ylim | effects: changes shared axes |
| matplotlib 9 | PolarAxes.draw | effects: drawing |
| matplotlib 10 | Axis.set_tick_params | effects: changes tick objects |
| matplotlib 11 | Text.get_window_extent | library: text layout by a renderer |
| matplotlib 12 | Axes.hlines, vlines | effects: adds to the plot |
| matplotlib 13 | Path.make_compound_path | accepted |
| matplotlib 14 | Text.update | effects: changes a text object |
| matplotlib 15 | SymLogNorm | accepted |
