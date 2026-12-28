# Writing a Tessera package (stable version)

> **Decided, not built yet**, like [WRITING.md](WRITING.md), which comes first: it has the language and how to use a package. This page
> adds what you need when other people use your code. [CHANGES.md](CHANGES.md) covers both pages. *(proposed)* marks what is not decided.

A package has a `tessera.toml` and `src/lib.tes`. What stands there as `pub` is what others can use; every parameter and result of it
needs a type. `pub type` offers a type with its fields and cases, and `pub opaque type` hides them.

## Permissions

A program that uses your package has to allow what it does outside of the program:

- The names are those of `uses`, except that `process` names the programs: `process = ["git"]`. Such a program can do anything, so
  `sh` or `env` allow everything.
- `check`, `run`, `test` and `build` refuse a package that needs more, so your package never finds out while it runs and has no error to
  handle. A file that the system does not let it read is an `Err(fs.Denied)`, as for every program.
- Only the functions that somebody reaches count, and a function that they pass in counts as theirs. You cannot allow your own packages
  more than you may do yourself. The standard library needs no entry.
- An effect belongs to the package in whose code the name of the operation stands, such as `io.print`, whoever calls the function and
  wherever it was stored. Tasks need no permission, and neither does a file or a connection that somebody hands over.
- A new version that needs more stops everybody who updates, and the message says so. Ask for as little as you can.

*(The web is still proposed.)* With `net`, a package needs the permission to pick an address, not to use one that it is handed. So write a package that talks to a
server in this way, and it needs no entry:

```tessera
pub today(site: http.Site, city: String) → Result Weather (http.Error | JsonError)
  uses net
  ← Weather.fromJson(http.get(site, f"/today?city={url.encode(city)}")?)
```

The program picks: `site ← http.site(address)?` and then `weather.today(site, "Oslo")`. A `Site` leads to this one server.

## Changing a package without breaking anybody

**A new function, a new type:** just add it. A function or type of the same name in somebody's program comes first there.

**A new field in a record** breaks everybody who gives all fields. If it has a default, it breaks nobody who wrote the dots,
`⟨top: 2, ..⟩`; so tell your users to write them for settings.

**A better name or better parameters:** `replaced` keeps the old function working and says how to do without it. `check` gives a note at
each call, and `check --fix` puts the body in its place, here `size(⟨width: 3, height: 4⟩)` for `area(3, 4)`. Where that would change
what the program does, it leaves the call alone and says so. The body may only use what is public:

```tessera
## Takes a record now, so nobody mixes up width and height.
pub replaced area(width: I64, height: I64) → I64 ← size(⟨width, height⟩)
```

**No call can be rewritten without making something up:** write `deprecated`. `check` shows the comment, and `check --fix` leaves the
call alone:

```tessera
## Use isHeavy and pass the whole parcel.
pub deprecated heavy(weight: I64) → Bool ← weight > 20000
```

**Another result:** a function that does something else needs a name of its own. Do not change what an old name does.

**A type with a rule in a new function:** name its `make` in the comment and in what you write to your users, `Rate.make(⟨from, to, factor⟩)?`.
A plain record is refused there, unless its values are written out.

**Another look in text:** `f"{amount}"` works for every type from the start. If you change it later, other programs print something else, and
nothing warns them. So give a type its look in its first version, or wait for the next major version.

Remove old functions with the next major version, not before.

## Names for requirements

Several requirements of a type can get a name. A property below it is tested for each type that is used as a `Shape`, with random values
for the names that nothing explains, here `x`:

```tessera
group Shape s ←
  area(s) → F64
  name(s) → String
  property area(x) ≥ 0

report(shapes: Array s) → String
  where Shape s
  ← join(map(shapes, x ↦ f"{name(x)} {area(x)}"), "\n")
```
