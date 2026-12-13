# exact-plan-stream

A compiled plan as a stream a client can boot before it has all of it. The
server splits a plan into chunks; the client feeds the bytes it receives to an
`Assembler`, which after each whole chunk yields a complete plan that
`Plan::decode` has validated. Subtrees that have not arrived show as
placeholders; the last plan is the original, byte for byte.

## Compile, then split

The stock compiler writes a plan; this crate's CLI cuts it.

```sh
# From the exact checkout. `contract build` writes the plan the hosts run.
cargo run -p contract -- build path/to/app.contract -o app.plan

# The chunk stream, outline first: at most two levels of nodes per chunk.
cargo run -p exact-plan-stream -- split app.plan --max-depth 2 -o app.stream

# What the plan needs of a client, as JSON.
cargo run -p exact-plan-stream -- manifest app.plan

# Debugging: list the chunks, or write the plan the first k+1 chunks make.
cargo run -p exact-plan-stream -- chunks app.stream
cargo run -p exact-plan-stream -- assemble app.stream --upto 3 -o partial.plan
```

A backend serves `app.stream` as the body of a chunked HTTP response, or calls
`split` and `frame` itself and writes each frame as it is ready.
`--max-depth N` carries N levels of nodes below each chunk's root;
`--max-nodes N` caps the nodes a chunk carries. Without either, the whole view
tree is one chunk after the preamble.

## The stream

Frames: a little-endian u32 length, a kind byte, the payload. A reader needs a
length on a chunked HTTP body either way, and binary frames carry the plan's
fixed-width row bytes as they are, where NDJSON would cost a base64 pass and a
third more bytes. `FrameReader` reads frames from bytes split anywhere.

1. **Preamble.** The stream version; the plan's format version, format digest,
   kernel schema digest and compiler identity, which the client must match;
   the requirements manifest; the plan header; and every table except the view
   tree's, with the pool entries they reference. Last, the root's placeholder.
2. **Subtree** chunks, breadth first: each fills one placeholder an earlier
   chunk left, with the nodes below it down to the cut, their `bindings`,
   `handlers`, `looks` and `media` rows, the strings, code and data only they
   reference, and placeholders for the `View`s below the cut.
3. **Done**: pool entries nothing referenced, so the last plan is whole.

### Why the preamble holds what it holds

Bytecode names slots, derives, resources, mutations, types and functions by
row index, and handlers name actions. Keeping every one of those tables whole
from the first chunk keeps their ids in every assembled plan, so no bytecode
is rewritten, and the runner's state carry, which matches root slots by name
and type, finds the same state in each plan. Regions and their arms own child
state (`slots.owner` and the like name an arm), so they are there too; a
region whose parent node has not arrived hangs from its nearest ancestor that
has, in its own arm, and shows nothing until its arms' nodes arrive. The other
tables (theme, axes, font stacks, routes, texts, icons, keyframes, sounds)
are looked up at boot or by name and are small next to the tree. Only the view
tree (`nodes`, `bindings`, `handlers`, `looks`, `media`) streams; each
assembled plan renumbers those densely in their original order.

### Placeholders

Only a `View` is ever left pending, so the placeholder, also a `View`, is
always where a `View` may be: a text, image, control or SVG node travels with
its parent. The placeholder keeps the pending node's place, parent, arm and
order and its style rows (its layout), drops its handlers, props and surface,
and carries `testId="stream-pending"`, which a host can style as a skeleton.

### What a partial plan adds

A partial plan holds three things the original does not, gone from the last:
the `stream-pending` string and its two-instruction body; the placeholders'
binding rows, after every other; and one `args` row no range names, whose code
calls every bytecode function, since the decoder refuses a function no root
reaches and a function's only callers may not have arrived. Pool entries not
yet received are empty strings and zero bytes, which nothing references.
