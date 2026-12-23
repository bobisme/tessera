# Shields, Mongoose, Pencilblue (BugsJS)

20 bugs examined: 6 accepted, 9 `effects`, 4 `size`, 1 `library`, 0 `language`.
Stopped after the sixth accepted bug.

| Bug | Function that the fix changed | Decision |
|---|---|---|
| Shields-1 | `handleRequest` | `effects`: HTTP headers, timers and a shared request cache |
| Shields-2 | `makeBadgeData` | accepted. The fix also changes `makeBadge` (see Shields-4); this is the first changed function |
| Shields-3 | `BaseService._makeBadgeData` | accepted. The fix also adds `invokeHandler`, which is asynchronous |
| Shields-4 | `makeBadge` | `library`: doT templates compiled at run time, SVGO, and text widths from a font library. Note that the fixed line needs `toUpperCase`, and `std.text` has only `lower` |
| Mongoose-1 | `Model.compile` | `effects`: creates a class bound to a database connection |
| Mongoose-2 | `populate` | `effects`: database queries |
| Mongoose-3 | `Document.prototype._dirty` | accepted |
| Mongoose-4 | `preparePopulationOptions` (added by the fix) | accepted |
| Mongoose-5 | `MongooseDocumentArray.prototype._cast` | `effects`: links live documents to their parent by changing them |
| Mongoose-6 | `SchemaArray` | `size`: a constructor that needs the classes of all schema types and `utils.clone` |
| Mongoose-7 | `Query.prototype._findAndModify` | `effects`: database |
| Mongoose-8 | `Document.prototype.update` | `effects`: database |
| Mongoose-9 | `define` | `effects`: installs getters and setters on a shared prototype |
| Mongoose-10 | `MongooseDocumentArray.prototype.toObject` | `size`: one line, but it needs `Document.toObject`, `applyGetters` and `clone`, together well over 80 lines |
| Mongoose-11 | `Query.prototype._applyPaths` | accepted, third for Mongoose. The recursive form was refused; see `Mongoose-11/attempt.tes` |
| Pencilblue-1 | `Localization.unregisterLocale` | `size`: with `unregisterLocalization`, `parseLocale`, `findKeyBlock` and `formatLocale` |
| Pencilblue-2 | `AdminNavigation.add` / `remove` | `size`: needs `buildNavigation` and about 280 lines of default navigation |
| Pencilblue-3 | the HTML error formatter, `_registerRoute` | `effects`: changes the current request and a shared route table |
| Pencilblue-4 | `CustomObjectService.prototype.deleteForType` | `effects`: database |
| Pencilblue-5 | `MediaService.parseMediaFlag` | accepted |

Mongoose-12 to Mongoose-29 were not examined for the log, because Mongoose had its three ports. Pencilblue-6 and
Pencilblue-7 were not reached. Their diffs were printed at the start together with all others.

A mistake in the procedure: one `tessera fmt --check` loop used `ports/*/` and so also read the ports of other
agents. It wrote nothing and showed only the names of unformatted files.
