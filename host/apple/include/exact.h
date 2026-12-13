/* exact.h — the Apple host's C ABI (LLP 1008 §4; LLP 1031 D2).
 *
 * Session calls take a runtime handle: exact_create() hands one out (a u32,
 * never 0, never reused) and exact_destroy() frees everything attributable
 * to it — the runner, its executor, its buffers, its journal. More than one
 * runtime may live in a process; each is called on one thread (the
 * presenter's main thread). A call on a destroyed handle, or one made while
 * another call is in progress on the same runtime (from a callback), is
 * refused with a batch whose error says so — never a trap.
 * A re-entrant refusal also says "busy":true: no runner turn completed, so
 * the presenter must keep its clock, timers, motion and owed canvas draws.
 *
 * The web host's buffer discipline over C: the app never hands the host a
 * pointer the host did not give out. exact_in(rt, len) resizes the runtime's
 * input buffer and returns its address; the app writes a payload there.
 * Every other call returns the length of the output buffer, whose address
 * exact_out(rt) reports; the app reads a UTF-8 JSON batch from it:
 *   {"ops":[...],"timers":bool,"motion":bool,"clock":ms,"error":null|"..."}
 * with ops create / props / style / children / destroy / roots / frame /
 * content / present / surface / surfaceWork / command (host/apple/src/batch.rs).
 *
 * Text measurement and the plan-scoped font catalog are the calls the other
 * way, set per runtime before its first boot: exact_set_measure registers
 * the measure function, exact_set_fonts the catalog hook a boot calls
 * synchronously before the first paragraph is measured, exact_set_wake the
 * callback a request's reply queues (LLP 1016 D2). Strings are UTF-8 bytes
 * with lengths, never NUL-terminated. Points throughout.
 */
#ifndef EXACT_H
#define EXACT_H
#include <stddef.h>
#include <stdint.h>

/* The ABI's version: part of the compatibility id (LLP 1030 D3a). */
#define EXACT_ABI_VERSION 28

#ifdef __cplusplus
extern "C" {
#endif

/* Process-wide, asynchronous and safe on main (LLP 1162.000 D4).
 * begin: top of main, with ActivePrewarm. launched: delegate initializer.
 * opened: didFinishLaunching once a person is known to have opened the app.
 * Repeated or reordered calls never send a definition twice. */
void exact_preloads_begin(uint32_t prewarm);
/* read_store: 0 leaves the store to the boot; 1 also reads the app's store
 * on a thread of its own, for the first boot to take unless something writes
 * the store first, protected data becomes unavailable, or the launch window
 * expires (only when exact_preloads_begin ran at main, so pass 1 only once
 * the composition has run and with protected data available); 2 discards any
 * in-flight or ready early store without marking the launch. */
void exact_preloads_launched(uint32_t read_store);
void exact_preloads_opened(void);
/* From then on, a Rust panic first writes {"message","location"} as JSON to path, a
 * UTF-8 file path. The first call wins. */
void exact_note_panics(const char *path);
/* Absolute seconds on CACurrentMediaTime's mach_absolute_time clock, zero if
 * unobserved. committed marks the Rust batch; sequence identifies its last
 * runner commit. Read from any thread; these calls never wait for launch I/O. */
typedef struct ExactPreloadMark {
    double handed, completed, committed;
    uint64_t sequence;
} ExactPreloadMark;
uint32_t exact_preloads_count(void);
ExactPreloadMark exact_preloads_mark(uint32_t index);
/* Full UTF-8 byte count, copying min(capacity, count) bytes without a NUL.
 * A null buffer reads only the size. An invalid index returns zero. */
size_t exact_preloads_name(uint32_t index, uint8_t *out, size_t capacity);

/* A runtime handle (LLP 1031 D2). 0 is never a runtime. */
typedef uint32_t ExactRuntime;

/* Raster accounts outlive replaceable runtimes. Handles are process-unique;
 * charge/lease release is worker-safe and never requires a live Runtime. */
typedef struct ExactRasterDemand {
    uint64_t view, view_generation, source, generation;
    uint32_t width, height, natural_width, natural_height;
    uint32_t priority; /* 0 visible, 1 overscan */
    uint32_t variant;  /* storage (LLP 1100 D7): 1 sRGB8, 2 own-space 8, 3 deep 16F, 4 HDR 16F, 5 reduced 8 */
    uint64_t encoded_bytes, header_bytes, stride, scratch_bytes;
    uint32_t rank;     /* viewport order within priority (smaller = closer / more urgent) */
} ExactRasterDemand;
typedef struct ExactRasterWork {
    uint64_t permit, session, source, generation, charge;
    uint32_t width, height, variant;
} ExactRasterWork;
typedef struct ExactRasterReady { uint64_t lease, payload, request; } ExactRasterReady;
typedef struct ExactRasterStats {
    uint64_t resident_bytes, reserved_bytes, pinned_bytes, cold_bytes, retiring_bytes, peak_bytes;
    uint64_t queued, running, ready, delivery_cells, pending_jobs, subscribers, cold_entries;
    uint64_t dedup_hits, cancelled, evicted, process_running, last_refusal, waiting_budget;
} ExactRasterStats;
/* A session holding up to `budget` decoded bytes (at least 32 MiB): what
   views pin plus a cache of what they left. */
uint64_t exact_raster_session_create(uint64_t budget);
/* Update capacity without releasing displayed or in-flight backings. */
void exact_raster_session_budget(uint64_t session, uint64_t budget);
/* Retain the most recently used cold pictures within `bytes`. */
void exact_raster_session_trim(uint64_t session, uint64_t bytes);
/* Drop a source generation's cold pictures, preserving live requests and leases. */
void exact_raster_session_trim_generation(uint64_t session, uint64_t generation);
/* Forget a source's decoded entries, preserving surviving backing charges. */
void exact_raster_session_retire_generation(uint64_t session, uint64_t generation);
/* 0 reset, 1 pause, 2 resume, 3 shutdown, 4 trim, 5 wake a worker (a source to read),
   6 set process decode concurrency (first argument is the running limit, clamped to 1..4). */
void exact_raster_session_control(uint64_t session, uint32_t op);
uint64_t exact_raster_request(uint64_t session, ExactRasterDemand demand);
void exact_raster_cancel(uint64_t session, uint64_t request);
uint32_t exact_raster_status(uint64_t session, uint64_t request);
/* The gate's wakes so far: read before a worker looks for a source to read,
   and passed to next_decode, which then returns at once at any wake since. */
uint64_t exact_raster_wake_sequence(void);
ExactRasterWork exact_raster_next_decode(uint32_t timeout_ms, uint64_t since);
uint32_t exact_raster_is_cancelled(uint64_t permit);
/* Transfers one retained immutable native payload, even on stale completion.
 * Scratch must already be gone. release(payload) may run on any thread. */
uint32_t exact_raster_complete(uint64_t permit, uint64_t payload, void (*release)(uint64_t), uint64_t bytes);
void exact_raster_fail(uint64_t permit);
void exact_raster_charge_release(uint64_t charge);
/* Take one ready request's lease, freeing its delivery cell, or, with request 0,
   the next result still holding one; a zero lease means none was ready. */
ExactRasterReady exact_raster_take_ready(uint64_t session, uint64_t request);
void exact_raster_lease_release(uint64_t lease);
ExactRasterStats exact_raster_stats(uint64_t session);

/* Width/height offers below zero mean "as the content wants". */
#define EXACT_MAX_CONTENT (-1.0f)
#define EXACT_MIN_CONTENT (-2.0f)

typedef struct ExactTextRun {
    const uint8_t *text;   /* UTF-8, not NUL-terminated */
    size_t len;            /* bytes */
    float font_size;       /* points */
    uint16_t font_weight;  /* CSS 100–900 */
    uint16_t font_family;  /* font stack id, or the control font's */
    uint8_t italic;        /* 1 for italic */
    uint8_t has_line_height; /* 0 normal, 1 explicit used length */
    float line_height;     /* points; zero is a real length */
    float letter_spacing;  /* points per glyph */
    uint8_t font_variant_numeric; /* CSS bits: 1 tabular-nums (the face's tnum) */
    uint8_t font_variant_ligatures; /* CSS font-variant-ligatures as the kernel's FontVariantLigatures bits */
    float font_stretch;    /* CSS font-stretch, percent of normal width */
    uint8_t variation_count;      /* CSS font-variation-settings: axes set */
    uint32_t variation_tags[8];   /* each a big-endian OpenType tag ('wght') */
    float variation_values[8];    /* in the axis's own units */
    uint8_t optical_sizing_none;  /* 1 for CSS font-optical-sizing: none */
    uint8_t feature_count;        /* CSS font-feature-settings: features set */
    uint32_t feature_tags[16];    /* each a big-endian OpenType tag ('tnum') */
    uint32_t feature_values[16];  /* 0 off, 1 on, more an alternate's index */
    /* LLP 1011.002: 1 when the run is an image in the paragraph's text, its text U+FFFC
     * and its box these points wide and tall, raised box_shift from where box_align
     * (0 baseline, 1 middle, 2 text-top, 3 text-bottom, CSS vertical-align) puts it. */
    uint8_t inline_box;
    uint8_t box_align;
    float box_width, box_height, box_shift;
    /* Its inline boxes' padding, border and margin before its first glyph and after
     * its last, in points, start and end by the paragraph's direction. */
    float inline_start, inline_end;
    /* Cloned inline-box break insets (box-decoration-break: clone, LLP 1093 §5). */
    float clone_start, clone_end, join_start, join_end;
} ExactTextRun;

/* Evidence of the host's local-network fact from @exact/local-network
 * (LLP 1133.036 D8): 0 granted, 2 denied. Returns 1 if the fact moved. */
uint32_t exact_local_network_report(uint32_t state);

/* LLP 1053 G5. CSS white space collapsing (normal, nowrap, pre-line) of a paragraph's
 * runs, the one algorithm the measurer applies before each measure callback. `utf8` is
 * the runs joined, `lens` their byte lengths, `white_space` as in ExactMeasureRequest.
 * Returns 0 when nothing collapses (outputs
 * untouched), else the edit count + 1, writing the collapsed text (<= len bytes),
 * each run's collapsed length, and up to edit_cap edits: from collapsed UTF-16 offset
 * `utf16` on, the source offset is collapsed + `removed`. Null outputs query. */
typedef struct ExactCollapseEdit { size_t utf16, removed; } ExactCollapseEdit;
size_t exact_text_collapse(const uint8_t *utf8, size_t len, const size_t *lens, size_t count,
    uint8_t white_space, uint8_t *out, size_t *out_lens, ExactCollapseEdit *edits, size_t edit_cap);

/* LLP 1053.000 D4. This platform's name (platform 0 iOS, 1 macOS) for a backgroundMaterial:
 * its length and static bytes at *out, `~` first when another is drawn in its place; 0 when
 * the schema has no such material. */
size_t exact_material_platform(const uint8_t *name, size_t len, uint8_t platform, const uint8_t **out);

/* LLP 1066. Resolve length stops/repetition for a painted box. UTF-8 CSS in,
 * JSON out; returns bytes needed, writing nothing when cap is too small.
 * tint is null or the painting view's effective tint as four floats: extended
 * sRGB red, green and blue, unclipped, then alpha 0-1. */
size_t exact_gradient(const uint8_t *css, size_t len, float width, float height,
                      uint8_t dark, const float *tint, uint8_t *out, size_t cap);

/* #661. One period of a repeating linear gradient, as exact_gradient answers a gradient:
 * its stops over the period and `line`, the period's first stop to its last, in the box.
 * Returns 0 for any other gradient or a box with no extent along the line. */
size_t exact_gradient_cycle(const uint8_t *css, size_t len, float width, float height,
                            uint8_t dark, const float *tint, uint8_t *out, size_t cap);

/* LLP 1077 D1. A box outline with shaped corners as one closed polygon: `shape` 4 K values
 * (NaN is -exact-continuous), `radii` 8 (top-left first, horizontal then vertical, reduced).
 * Writes x,y pairs into `out` when `cap` holds them all; returns the point count. */
size_t exact_corner_outline(const float *shape, float x, float y, float width, float height,
    const float *radii, float *out, size_t cap);

/* A style owns this environment snapshot until destroy. Values: top, right, bottom, left,
 * viewport width/height (the window's when a sheet is open), segment cols/rows, the layout
 * regions' count (0 or 20) and the regions (LLP 1123 D10), the title-bar area's count (0 or 4)
 * and its x,y,w,h, x,y,w,h per segment, then the root font size. create copies them and parses the UTF-8
 * expression; NULL for malformed input.
 * resolve borrows a live context; destroy consumes it exactly once (NULL is allowed). */
void *exact_calc_create(const uint8_t *text, size_t len, const double *values, size_t count);
double exact_calc_resolve(const void *context, double basis);
void exact_calc_destroy(void *context);

/* A press edge's track for one property (LLP 1061 D7 "Timing" item 1), independent of runtime: pure calls
 * the presenter makes at a touch, which never wait on the runtime's owner. `property` indexes background-color,
 * color, opacity, translate, scale; `transition` is the item the node's `press_timing` carries for it (`count`
 * numbers). The track moves toward progress `to` (1 pressed, 0 at rest) from `now` seconds on the host's clock:
 * from where `previous`, the track it interrupts, is then (reversed as CSS Transitions 1 §3.1 says, a spring
 * keeping its velocity), else from `shown`. `distance` is how far one unit of progress moves the property, which
 * a spring settles against. Returns the track, which the next edge passes as `previous`, or NULL when nothing
 * moves and it lands at once at `to`; exact_press_track_free consumes it once (NULL is allowed). */
typedef struct ExactPressTrack {
    double delay;       /* seconds from `now` until it starts moving (negative: partway) */
    double duration;    /* seconds from there to its end */
    double from, to;    /* its progress where its cubic begins (what shows through a delay), and at its end */
    double bezier[4];   /* its curve from `from` to `to` (x1, y1, x2, y2) when `keyframes` is 0 */
    uint32_t keyframes; /* else how many keyframes exact_press_track_keyframes writes: seconds from `now`,
                         * ascending from 0 to the end, and the progress there, played straight between; two
                         * at one time are a jump to the later */
} ExactPressTrack;
void *exact_press_track(uint32_t property, const double *transition, size_t count, const void *previous,
                        double shown, double to, double now, double distance, ExactPressTrack *out);
void exact_press_track_keyframes(const void *track, double *times, double *values, size_t count);
void exact_press_track_free(void *track);

/* A box's spring transition as the presenter samples it (LLP 1055.001 §3), independent of runtime: writes the
 * offsets from its target of a spring with these parameters released `displacement` from it at `velocity`
 * (units per second), `count` of them on the engine's sample grid from release, as a batch's `sp` spec names it. */
void exact_spring_offsets(double stiffness, double damping, double mass, double displacement, double velocity,
                          double *out, size_t count);

/* LLP 1043.000 D5-D7. Same-thread TextShape lifetime, independent of runtime.
 * Non-null buffers must be aligned and valid for their stated counts. */
typedef struct ExactFlowPair { float x, y; } ExactFlowPair;
typedef struct ExactFlowShape {
    uint32_t kind; /* 0 circle, 1 ellipse, 2 round-rect, 3 nonzero polygon, 4 spans, 5 evenodd polygon */
    float x, y, a, b, radius;
    const ExactFlowPair *pairs;
    size_t count;
} ExactFlowShape;
typedef struct ExactFlowFragment {
    size_t start, end, utf16_start, utf16_end, paint_start, paint_end;
    float x, y, width, available;
    uint8_t hyphenated;
    uint32_t line;
} ExactFlowFragment;
typedef struct ExactFlowResult { size_t count; float height; size_t bytes; uint8_t complete, clamped; } ExactFlowResult;
/* Advances: one per UTF-16 unit; cluster advance at its lowest string index.
 * Words: ascending UTF-16 line-break boundaries between Thai, Lao, Khmer or
 * Myanmar letters, the walker's only breaks inside such a run (it has no dictionary). */
uint64_t exact_textflow_prepare(const uint8_t *utf8, size_t len,
    const float *advances, size_t count, const uint32_t *words, size_t word_count,
    uint32_t overflow_wrap, uint32_t white_space, float hyphen_advance);
/* Returns required count, height, and completion. Writes min(count,cap); null output
 * is a query. max_lines counts bands (0 = no line clamp). Reject incomplete output
 * unless clamped is set; guard exhaustion requires ordinary paragraph fallback. */
ExactFlowResult exact_textflow_flow(uint64_t handle, const ExactFlowShape *shapes, size_t count,
    float width, float line_height, float font_size, uint32_t max_lines, uint32_t direction,
    ExactFlowFragment *out, size_t cap);
/* Zero, stale, and repeated free are harmless. */
void exact_textflow_free(uint64_t handle);
/* Where a line may end in a paragraph (Chrome's opportunities, the walker's):
 * ascending UTF-16 offsets, the last its length. Words as in prepare. Writes
 * min(count,cap) to out (null is a query); returns count, 0 for invalid UTF-8. */
size_t exact_text_line_breaks(const uint8_t *utf8, size_t len,
    const uint32_t *words, size_t word_count, uint32_t *out, size_t cap);
/* LLP 1001 §6: where Blink's scorer breaks a balanced paragraph of `lines` greedy
 * lines in `width` (the first line's less `indent`), its block's font `font_size`.
 * `count` break opportunities in order, the last the paragraph's end: where a line
 * ending there ends, where the next starts, both from the paragraph's start, and
 * whether it shows a hyphen. Writes the lines - 1 indices where lines break; returns
 * their count, 0 where the scorer gives nothing (bisect, or keep the greedy lines). */
size_t exact_text_balanced_breaks(float width, float indent, float font_size, uint32_t justified,
    const float *ends, const float *nexts, const uint8_t *hyphens, size_t count, size_t lines,
    uint32_t *out, size_t cap);

/* LLP 1060.000 D3: natural text's base direction per paragraph (UAX #9 P2, P3 at its
 * paragraph separators; `fallback` where one has no strong character): 0 ltr, 1 rtl.
 * Writes min(count,cap) to out (null is a query); returns count, 0 for invalid UTF-8. */
size_t exact_text_paragraph_bases(const uint8_t *utf8, size_t len, uint8_t fallback, uint8_t *out, size_t cap);

typedef struct ExactMeasureRequest {
    uint32_t view, node_index, node_generation;
    uint64_t revision;
    const ExactTextRun *runs;
    size_t count;
    ExactTextRun strut;    /* paragraph minimum line box, empty text */
    float width;           /* points, or EXACT_MAX_CONTENT / EXACT_MIN_CONTENT */
    float height;          /* points, or EXACT_MAX_CONTENT / EXACT_MIN_CONTENT */
    uint8_t align;         /* 0 left, 1 center, 2 right, 3 justify */
    uint32_t line_clamp;   /* 0 = unlimited */
    uint8_t overflow_wrap; /* 0 normal, 1 break-word, 2 anywhere */
    uint8_t white_space;   /* 0 normal, 1 pre-wrap, 2 nowrap, 3 pre-line, 4 pre; runs arrive collapsed unless 1 or 4 */
    uint8_t direction;     /* 0 ltr, 1 rtl */
    const ExactFlowShape *exclusions;
    size_t exclusion_count;
    uint8_t markup;        /* 1: the one run is Markdown source; expand it with exact_markup_pieces (LLP 1045 D3);
                              2: it is a Markdown text area's value; lay it out as its editor does (exact_markup_style) */
    float text_indent;     /* CSS text-indent, points: the first line's inset from its start edge */
    uint8_t hyphens;       /* CSS hyphens: 0 manual (the initial value), 1 none (soft hyphens already arrive as U+034F), 2 auto */
    const uint8_t *lang;   /* the document language, UTF-8 (auto's hyphenation points); lang_len 0 is unknown */
    size_t lang_len;
    uint8_t text_box_trim;  /* CSS text-box-trim: 0 none, 1 trim-start, 2 trim-end, 3 trim-both */
    uint8_t text_box_over;  /* text-box-edge over: 0 text, 1 cap, 2 ex */
    uint8_t text_box_under; /* text-box-edge under: 0 text, 1 alphabetic */
    uint8_t text_wrap_style; /* CSS text-wrap-style: 0 auto, 1 balance (LLP 1001 §6) */
    const uint8_t *atoms; size_t atoms_len; /* LLP 1045.000 D2: a Markdown paragraph's `atoms` JSON, UTF-8; 0 length for none */
    const uint8_t *faces; size_t faces_len; /* its `atomFaces` JSON */
    uint8_t natural;       /* 1: natural text (LLP 1060.000 D3): each paragraph's base is
                              exact_text_paragraph_bases's, `direction` its fallback and alignment's */
    uint8_t has_markup_line_height_ratio; /* 1 if display pieces resolve the source's unitless line height */
    double markup_line_height_ratio;
    uint8_t renewed; /* 1: this view was just rebound to another list item (LLP 1078) */
} ExactMeasureRequest;

/* LLP 1045 D3/D4. Markdown source into display pieces, the same for measure and paint. */
typedef struct ExactMarkupPiece {
    const uint8_t *text; size_t len;   /* UTF-8, not NUL-terminated; may end in a newline */
    float scale;                        /* font size relative to the node's */
    uint16_t font_weight;               /* CSS weight; 0 keeps the node's */
    uint8_t italic, mono, strike;
    uint8_t role;                       /* 0 ink, 1 code, 2 link, 3 marker, 4 quote */
    const uint8_t *href; size_t href_len; /* a link's target; null when none */
    float indent;                       /* CSS px: the head indent of the paragraph it is in (a list item's) */
    uint8_t hang;                       /* 1: a list marker, hung before the indent, its end at it */
    const uint8_t *atom; size_t atom_len; /* LLP 1045.000 D6: an inline atom's JSON {kind,role,icon,title,href,source,start,end,color,background,direction}, its text the label, its colours its face's paint in the colour wire form (null for the kind's), its direction its face's (ltr, rtl, or empty for its line's); null otherwise */
} ExactMarkupPiece;
/* LLP 1045.000 D2: a node's `atoms` and `atomFaces` JSON, parsed once; pass the handle (0 for none)
 * to the calls below that take `atoms`, and free it with exact_markup_free. */
uint64_t exact_markup_atoms(const uint8_t *kinds, size_t kinds_len, const uint8_t *faces, size_t faces_len);
/* Writes the pieces and their count, valid until exact_markup_free(handle). Zero on invalid UTF-8. */
uint64_t exact_markup_pieces(const uint8_t *utf8, size_t len, uint64_t atoms, const ExactMarkupPiece **out, size_t *count);
/* Styling for an editor, as JSON (see host/apple/src/markup.rs `style`): paragraphs, spans, hidden
 * ranges, replacements and link destinations over the source in UTF-16 units; the selection reveals
 * markers it touches, never a link destination (sel_start UINT32_MAX for none). Valid until
 * exact_markup_free(handle). */
uint64_t exact_markup_style(const uint8_t *utf8, size_t len, uint64_t atoms, uint32_t sel_start, uint32_t sel_end, const uint8_t **out, size_t *count);
/* UTF-16 replacement JSON: {replacements:[[start,end,text],...],selection:[start,end]}.
 * Invalid commands return {error:...}; the original source is unchanged. */
uint64_t exact_markup_edit(const uint8_t *utf8, size_t len, uint32_t start, uint32_t end,
    const uint8_t *command, size_t command_len, const uint8_t *argument, size_t argument_len,
    const uint8_t **out, size_t *count);
/* {formats:string,mixed:bool,link:string,unavailable:string,atom:string}; token lists use spaces. */
uint64_t exact_markup_selection(const uint8_t *utf8, size_t len, uint64_t atoms, uint32_t start, uint32_t end,
    const uint8_t **out, size_t *count);
/* Raw UTF-8 plain text, sharing the same handle lifetime; `spoken` 1 reads each atom as its
 * accessible name (its face's `ariaLabel`, else its label), 0 as its label. */
uint64_t exact_markup_plain(const uint8_t *utf8, size_t len, uint64_t atoms, uint8_t spoken, uint32_t start, uint32_t end, const uint8_t **out, size_t *count);
/* LLP 1045 D11: each source line's direction under `paragraphDirs` `auto`, as the web editor decides
 * it: one ASCII digit per line, 0 none, 1 left to right, 2 right to left. Same handle lifetime. */
uint64_t exact_markup_auto(const uint8_t *utf8, size_t len, uint64_t atoms, const uint8_t **out, size_t *count);
void exact_markup_free(uint64_t handle);

typedef struct ExactMetrics {
    float width;
    float height;
    float baseline;        /* top to first alphabetic baseline; -1 = unknown;
                              -2 = pending native metrics for this revision */
} ExactMetrics;

uint32_t exact_text_ready(ExactRuntime rt, uint32_t index, uint32_t generation, uint64_t revision);

typedef ExactMetrics (*ExactMeasureFn)(void *ctx, const ExactMeasureRequest *request);

/* The plan's declared faces, synchronously before first layout. The strings
 * are UTF-8 and live only for the callback. This is a host seam, not an
 * exact_out() batch: that buffer continues to carry kernel ops only. */
typedef struct ExactFontFace {
    const uint8_t *family;
    size_t family_len;
    const uint8_t *source;
    size_t source_len;
    uint16_t stack;
    uint16_t weight;       /* CSS weight, or the low end of a variable face's range */
    uint16_t weight_max;   /* the range's high end; equal to weight for one weight */
    uint16_t stretch_min;  /* widths in tenths of a percent; 1000 is normal */
    uint16_t stretch_max;
    uint8_t italic;
} ExactFontFace;

typedef struct ExactFontCatalog {
    const ExactFontFace *faces;
    size_t count;
} ExactFontCatalog;

typedef void (*ExactFontsFn)(void *ctx, const ExactFontCatalog *catalog);

/* A declared face whose file is WOFF2, decoded to the font it compresses
 * (LLP 1019 D5). Calls `answer` once, with `ctx`, before returning: with the
 * font, returning 1, or with why the bytes are not a WOFF2 font this decodes,
 * as UTF-8, returning 0. The bytes live only for that call. A null `bytes`
 * or `answer` returns 0 and calls nothing. */
typedef void (*ExactFontAnswerFn)(void *ctx, const uint8_t *bytes, size_t len);
uint8_t exact_font_sfnt(const uint8_t *bytes, size_t len, void *ctx, ExactFontAnswerFn answer);

/* A plan streamed over a long-lived connection (exact-plan-stream's
 * `Connection`), assembled on the device. `exact_plan_stream_open` makes a
 * connection's assembler, freed by `exact_plan_stream_close`; one thread at a
 * time uses it. `push` takes received bytes and calls `answer` for each event
 * but the plans: 1 hello (UTF-8 text), 2 revision ({"id","label"}),
 * 3 refused (text), 4 failed ({"revision","reason"}: that revision's other
 * chunks are skipped), 5 complete ({"revision"}, with the revision's whole
 * plan as bytes), 7 error (text). It returns 1 when a plan waits for `take`,
 * 0 when none does, and 2 when the framing is lost: reconnect. `take`
 * assembles the newest plan once, however many chunks arrived, and answers it
 * as 6 latest ({"revision","label","chunks","pending","done"}, with the plan
 * as bytes), returning 1; 0 when none waits; 2 when it did not assemble.
 * `exact_plan_manifest` answers a plan's requirements manifest as JSON, kind
 * 0, returning 1, or why the bytes are no plan, kind 7, returning 0. Text and
 * bytes live only for the call. */
typedef void (*ExactPlanStreamFn)(void *ctx, uint32_t kind, const uint8_t *text, size_t text_len, const uint8_t *bytes, size_t bytes_len);
void *exact_plan_stream_open(void);
void exact_plan_stream_close(void *stream);
uint32_t exact_plan_stream_push(void *stream, const uint8_t *bytes, size_t len, void *ctx, ExactPlanStreamFn answer);
uint32_t exact_plan_stream_take(void *stream, void *ctx, ExactPlanStreamFn answer);
uint8_t exact_plan_manifest(const uint8_t *plan, size_t len, void *ctx, ExactPlanStreamFn answer);

/* A request's reply is queued (LLP 1016 D2): called on the executor's
 * thread, carrying only ctx; the host hops to the runtime's thread and calls
 * exact_pump. May be NULL: replies then wait for the next exact_pump. A
 * wake may arrive after exact_destroy (a job already running): the host
 * looks its ctx up among its live sessions and drops a stranger's. */
typedef void (*ExactWakeFn)(void *ctx);

/* Lifecycle. */
ExactRuntime exact_create(void);
void exact_destroy(ExactRuntime rt);
/* LLP 1104: the platform control font, registered by the host before layout. */
typedef struct {
    const uint8_t *family; size_t family_len;
    float size; uint16_t weight; uint8_t italic;
} ExactControlFont;
/* kind: 0 field/textarea, 1 mini, 2 small, 3 medium/default, 4 large button,
 * 5 a plain bar item's title (LLP 1141.004 D3; size 0 where the host has none),
 * 6 mini, 7 small, 8 medium, 9 large single-line field (size 0 where the host
 * keeps kind 0 for every size, e.g. iOS UITextField).
 * family_id: the font id kernel text carries for the control font; the host
 * binds it to its kind 0 font. */
typedef ExactControlFont (*ExactControlTextFn)(void *ctx, uint8_t kind, uint16_t family_id);
/* kind: 0 field, 1 secure, 2 search, 3 textarea; plus 4 for a field in a
 * grouped list's row (LLP 1116.005 D2), borderless in its cell on iOS.
 * control_size: 0 mini, 1 small, 2 medium, 3 large (2 for textarea). */
typedef struct {
    uint8_t kind; uint8_t control_size; uint16_t family_id; float size; uint16_t weight; uint8_t italic;
} ExactFieldChromeRequest;
typedef struct {
    float top, right, bottom, left, minimum_height; uint8_t provisional;
} ExactFieldChrome;
typedef ExactFieldChrome (*ExactFieldChromeFn)(void *ctx, const ExactFieldChromeRequest *request);
/* LLP 1069.011.001 D11: identical face/row JSON for sizing and drawing. */
typedef struct {
    const uint8_t *face; size_t face_len; uint8_t width_kind; float width;
} ExactButtonMeasureRequest;
typedef struct { float width, height; uint8_t provisional; } ExactButtonMeasure;
typedef ExactButtonMeasure (*ExactButtonMeasureFn)(void *ctx, const ExactButtonMeasureRequest *request);
void exact_set_button_measure(ExactRuntime rt, ExactButtonMeasureFn measure);
/* The segmented control a host draws for a tablist or radio group, measured
 * before the layout that places it. A segment's kind: 0 words (text), 1 a
 * native button's symbol (text, its SF Symbol name; empty for a custom icon,
 * on iOS and tvOS only), 2 a picture (iOS and tvOS only). control_size: 0 mini,
 * 1 small, 2 medium, 3 large. The answer is the control's narrowest width then
 * its height in out: 1 when it says, 0 when not. */
typedef struct {
    uint8_t kind; const uint8_t *text; size_t text_len;
} ExactSegment;
typedef struct {
    const ExactSegment *segments; size_t count; uint8_t control_size;
} ExactSegmentedRequest;
typedef uint8_t (*ExactSegmentedMeasureFn)(void *ctx, const ExactSegmentedRequest *request, float *out);
void exact_set_segmented_measure(ExactRuntime rt, ExactSegmentedMeasureFn measure);
void exact_set_control_text(ExactRuntime rt, ExactControlTextFn text, ExactFieldChromeFn chrome);
uint32_t exact_control_text_changed(ExactRuntime rt);
/* LLP 1008 §3: the text engine rounds line boxes to another scale; every paragraph is measured again. */
uint32_t exact_text_scale_changed(ExactRuntime rt);

typedef struct {
    double datetime, now, relative_value;
    uint32_t relative_unit;
    double utc_offset;
    const uint8_t *format; size_t format_len;
    const uint8_t *locale; size_t locale_len;
    const uint8_t *time_zone; size_t time_zone_len;
} ExactTimeRequest;
/* Return the UTF-8 byte count, writing at most cap bytes. Zero: fallback children. */
typedef size_t (*ExactTimeFormatFn)(void *, const ExactTimeRequest *, uint8_t *, size_t);
void exact_set_time_format(ExactRuntime rt, ExactTimeFormatFn format);
/* LLP 1027.009 D1: an app's console line for the platform's log, called on the
 * runtime's thread as the runner journals it, once its host is the one presented:
 * method 0 log, 1 info, 2 warn, 3 error, 4 debug; the UTF-8 line, borrowed for
 * the call. NULL (the default): the lines stay in the journal only. */
typedef void (*ExactConsoleFn)(uint8_t method, const uint8_t *line, size_t len);
void exact_set_console(ExactRuntime rt, ExactConsoleFn console);
void exact_set_measure(ExactRuntime rt, ExactMeasureFn measure, void *ctx);   /* NULL: a monospace reference measurer */
/* LLP 1093 D6: each line box's bottom, in content coordinates, of the paragraph a request
 * answers, with exact_set_measure's context. Writes min(count, cap) floats and returns count.
 * NULL (the default) keeps every paragraph whole in a multi-column flow. */
typedef size_t (*ExactLinesFn)(void *ctx, const ExactMeasureRequest *request, float *out, size_t cap);
void exact_set_lines(ExactRuntime rt, ExactLinesFn lines);
/* LLP 1011.002 D2: where the paragraph a request answers put each inline box (a run with
 * inline_box set), its top left in content coordinates: x then y, one pair per box in run
 * order. Writes min(2 * count, cap) floats and returns 2 * count, with exact_set_measure's
 * context. NULL (the default) leaves each image at the paragraph's content origin. */
void exact_set_inline_boxes(ExactRuntime rt, ExactLinesFn boxes);
/* A symbol's natural size, measured before layout: an Apple symbol name or
 * icon-asset:<SVG source> for a catalog image (UTF-8, not NUL-terminated), its
 * point size and CSS weight. Writes width and height to out and returns 1,
 * or 0 when it cannot say; called with exact_set_measure's context, and only beside a text
 * measurer it registered: with the reference measurer, as with NULL (the default), a symbol is
 * the size its view reports. */
typedef uint8_t (*ExactSymbolFn)(void *ctx, const uint8_t *name, size_t len, float font_size, uint16_t font_weight, float *out);
void exact_set_symbol_measure(ExactRuntime rt, ExactSymbolFn measure);
void exact_set_wake(ExactRuntime rt, ExactWakeFn wake, void *ctx);
void exact_set_fonts(ExactRuntime rt, ExactFontsFn fonts, void *ctx);

/* The session's app module (LLP 1067.000). later(ctx, body, len, reply,
 * generation) is called on the executor's thread with a long native call's
 * JSON body and its runner generation; the host dispatches it to the main
 * thread and returns. Each reply is answered exactly once, from any thread,
 * with exact_app_reply: status 200 carries the JSON answer, status 600 a
 * refusal's error record ({"error": name, "message"?}), which rejects with an
 * error of that name, and any other status a refusal message. A null body and
 * reply reset the outgoing receiver's registrations on plan replacement or
 * callback detachment. call(ctx, body, len,
 * slot) is a native.call on the source's thread: the host answers it on the
 * main thread with exact_app_answer before returning. An interim status 102
 * reports library-load seconds as UTF-8 before the final answer (LLP 1067.000.001 D7).
 * exact_app_changed
 * announces a device topic (LLP 1016.002), on the main thread. */
typedef void (*ExactAppLaterFn)(void *ctx, const uint8_t *body, size_t len, void *reply, uint64_t generation);
typedef void (*ExactAppCallFn)(void *ctx, const uint8_t *body, size_t len, void *slot);
void exact_set_app_module(ExactRuntime rt, ExactAppLaterFn later, ExactAppCallFn call, void *ctx);
void exact_app_answer(void *slot, uint32_t status, const uint8_t *bytes, size_t len);
void exact_app_changed(ExactRuntime rt, const uint8_t *topic, size_t len);
/* Another session of the app announced a topic after a durable write
 * (LLP 1030.004 D2); this session's watching answers are asked again. */
void exact_peer_changed(ExactRuntime rt, const uint8_t *topic, size_t len);
void exact_app_reply(void *reply, uint32_t status, const uint8_t *bytes, size_t len);

/* A document the app kept was forgotten by the app (LLP 1069.010.000 D5):
 * called on a storage worker's thread with the object's device and inode;
 * the host takes it off NSDocumentController's recents on the main thread.
 * One hook for the process. */
typedef void (*ExactForgottenFn)(uint64_t device, uint64_t inode);
void exact_on_document_forgotten(ExactForgottenFn forgotten);

/* Buffers. exact_in returns NULL for a handle nobody holds. */
uint8_t *exact_in(ExactRuntime rt, size_t len);
const uint8_t *exact_out(ExactRuntime rt);
/* Copy the immutable binary bake receipt into exact_out; returns its length. */
uint32_t exact_baked_compat(ExactRuntime rt);
/* Copy the plan baked into the library into exact_out; returns its length. */
uint32_t exact_baked_plan(ExactRuntime rt);

/* Boot the plan baked into the library (or, exact_boot_plan, the input
 * buffer's first len bytes — the dev loop's restart, state carried) under a
 * viewport. `assets` is an optional UTF-8 asset root directory for sniffing
 * bundled image assets at admission (LLP 1047.001 §9.6); NULL/0 skips disk
 * reads (used for complete delivery generations). Returns the first batch's
 * length. A boot that fails leaves the running app, if any, exactly as it was. */
uint32_t exact_boot(ExactRuntime rt, float width, float height, const uint8_t *assets, size_t assets_len);
/* Snapshot-only boot: concatenated plan bytes, UTF-8 kind, and optional props
 * and configuration JSON. Pure boot reads no store or secrets. Timeline refresh
 * is the only data step. */
uint32_t exact_boot_entry(ExactRuntime rt, size_t plan, size_t kind, size_t props, size_t configuration, float width, float height, const uint8_t *assets, size_t assets_len);
/* A configured widget's refresh receives its placement's configuration: the
 * input buffer's first `configuration` bytes, JSON, or its defaults when zero. */
uint32_t exact_entry_timeline(ExactRuntime rt, double now_ms, double remaining_ms, size_t configuration, const uint8_t *receipt, size_t receipt_len, const uint8_t *module, size_t module_len);
/* Gallery-only query: a fresh data seam and scratch store, no host activation. */
uint32_t exact_refresh_entry(ExactRuntime rt, double now_ms, size_t configuration);
uint32_t exact_boot_plan(ExactRuntime rt, size_t len, float width, float height, const uint8_t *assets, size_t assets_len);
/* First root's launch viewport flags without settlement (bit 0: literal
 * viewport-fit=cover, bit 1: navigation root taking the whole view). Input
 * plan bytes of length len, or the baked plan when len is zero. */
uint32_t exact_plan_covers_viewport(ExactRuntime rt, size_t len);
uint32_t exact_prepare_plan(ExactRuntime rt, uint64_t token, size_t len, float width, float height, const uint8_t *assets, size_t assets_len);
/* Check every participant and commit in one owner job, without intervening turns. */
uint32_t exact_check_prepared(ExactRuntime rt);
uint32_t exact_commit_plan(ExactRuntime rt);
/* Admitted generation: concatenated plan, pairing receipt, compiled module.
 * A nonzero token supplies signed delivery facts. Identity and grants match
 * the binary; the caller admits the development origin or signed assets.
 * Requests in flight refuse it (`"requests":true`) unless let_go, nonzero
 * only for a dev generation past its settle window (LLP 1007 §6). */
uint32_t exact_prepare_module(ExactRuntime rt, uint64_t token, size_t plan, size_t receipt, size_t module, float width, float height, uint32_t let_go, const uint8_t *assets, size_t assets_len);
/* After first pixel: activate the data source (evaluate a TypeScript module)
 * without committing, so a presenter can run it off its own thread before
 * exact_data_ready. Optional; a no-op once activated. */
void exact_prepare_data(ExactRuntime rt);
/* Call after first pixel, never as a prerequisite to painting the baked frame. */
uint32_t exact_data_ready(ExactRuntime rt);
/* A peer committed to the shared store. Does not activate before first pixel. */
uint32_t exact_store_changed(ExactRuntime rt, uint32_t retry_only);
void exact_discard_plan(ExactRuntime rt);
/* Content has settled (a scroll came to rest): the tree and the motion
 * engine give back storage beyond the live nodes. Changes nothing shown. */
void exact_trim(ExactRuntime rt);
/* Every queued reply into the runner, on its thread: the batch of their
 * commits (empty when none). A request the app sends (LLP 1016) runs on the
 * library's own executor thread — ibex2::host — never through the host. */
uint32_t exact_pump(ExactRuntime rt, double now_ms);
/* Presenter-owned surface work uses the ordinary runner ticket. Kinds are
 * 2 refused, 3 unsupported, 4 aborted, 6 captured bytes, 7 restored. */
uint8_t exact_request_active(ExactRuntime rt, uint64_t ticket);
uint32_t exact_fulfill_surface(ExactRuntime rt, uint64_t ticket, uint32_t kind, size_t len, double now_ms);

/* LLP 1038 D5/D8: input URL -> UTF-8 canonical location in exact_out.
 * The launch setter takes that location before any boot/prepare call. */
uint32_t exact_location_of(ExactRuntime rt, size_t len);
/* NUL-delimited UTF-8 href, declared protocol, and path template; 0 if no match. */
uint32_t exact_protocol_location_of(ExactRuntime rt, size_t len);
/* LLP 1038 §7: 1 when the input location names a declared route (a followed
 * link to it navigates in the app), else 0. */
uint32_t exact_route_matches(ExactRuntime rt, size_t len);
/* The router's facts. Bit 0 (LLP 1115.000 D5.1): the route table declares
 * one location (a single route besides notfound, the root `/`), so a route
 * is pushed above it only by another query or an unmatched location. Bit 1
 * (LLP 1038 D5): the routes' `launch=` named where the running boot opened,
 * which a host shows as a link's place, not as its start. Not a batch. */
uint32_t exact_route_facts(ExactRuntime rt);
/* Before the first boot, the UTF-8 input location: a leading U+0001 marks the
 * manifest's `start_url`, which the routes' `launch=` may replace (LLP 1038
 * D5); a leading NUL an internal launch; anything else an external entry. */
uint32_t exact_set_launch_location(ExactRuntime rt, size_t len);
/* LLP 1115 D5: the location of the visit beneath visit `id` on its stack,
 * UTF-8 in exact_out, length 0 when none — where the host's own Back goes
 * for a route with no authored Back control. Not a batch. */
uint32_t exact_location_beneath(ExactRuntime rt, uint64_t id);
/* LLP 1115.000 D5.5: where the platform's Back goes from the selected
 * visit, the location beneath the selected stack's top, UTF-8 in exact_out;
 * length 0 at the stack's root or with no router. Not a batch. */
uint32_t exact_location_behind(ExactRuntime rt);
/* LLP 1115.000 D5.5: where the platform's Forward goes, the nearest
 * location Back left on the selected stack, UTF-8 in exact_out; length 0
 * when nothing is ahead. Not a batch. */
uint32_t exact_location_ahead(ExactRuntime rt);
/* A retained visit's canonical location, UTF-8 in exact_out; 0 when absent. */
uint32_t exact_visit_location(ExactRuntime rt, uint64_t id);
/* Return from source to an earlier destination in the selected stack, one commit. A batch. */
uint32_t exact_host_back_to(ExactRuntime rt, uint64_t source, uint64_t destination, double now_ms);
/* LLP 1133.016 D15 item 1: a package's call of the app's handler, the JSON
 * {"extension","handle","handler","args"} in the input buffer. The runner's
 * answer, JSON ({"text"} or {"error","message"}), goes to reply(ctx, answer,
 * len) once: during this call, or when the handler's own requests land on
 * the runner's thread. Not a batch. */
typedef void (*ExactInvokeReply)(void *ctx, const uint8_t *answer, uint32_t len);
void exact_module_invoke(ExactRuntime rt, size_t len, ExactInvokeReply reply, void *ctx);
/* LLP 1115 D5: the platform's own Back from visit `id` for a route with no
 * authored Back control under a root with no `navigate` handler: the
 * router's `back` as a commit of its own. A batch. */
uint32_t exact_host_back(ExactRuntime rt, uint64_t id, double now_ms);
/* LLP 1030.004 D2: the UTF-8 location in exact_in as a rooted window's only
 * visit, one commit. A batch. */
uint32_t exact_host_root(ExactRuntime rt, size_t len, double now_ms);
/* The runner's own go to the UTF-8 location in exact_in, a batch. */
uint32_t exact_host_go(ExactRuntime rt, size_t len, double now_ms);
/* Native Forward at the navigation root, a batch. */
uint32_t exact_host_forward(ExactRuntime rt, uint32_t root, double now_ms);
/* LLP 1075.003 §9.14: build the tab panels exact_in names, comma-separated
 * view ids, selecting none, a batch. */
uint32_t exact_build_tabs(ExactRuntime rt, size_t len, double now_ms);
/* LLP 1133.024 D2-D4: a received share, the JSON in exact_in
 * ({"root", "target", "share", "inbox"?}), a batch; before the boot its
 * location and tokens become the launch's, and exact_share_land, after
 * storage is configured, lands its files (a batch). */
uint32_t exact_share(ExactRuntime rt, size_t len, double now_ms);
uint32_t exact_share_land(ExactRuntime rt);
/* kind: 0 = press, 1 = change, 2 = hover in, 3 = hover out, 4 = focus,
 * 5 = blur, 6 = key, 7 = submit, 8 = load (no payload: an image's natural size
 *      is what the host reported with exact_intrinsic), 9 = iframe message,
 * 10 = contextmenu, 11 = dblclick, 12 = swiperight, 13 = scroll (UTF-8 scrollLeft,scrollTop),
 * 14 = navigate (UTF-8 location; navigation root only, LLP 1038 D8),
 * 15 = heightrelease, 16 = transformgeometry, 17 = transformrelease,
 * 18 = reorder (collection move payload),
 * 20 = pan (UTF-8 dx,dy; incremental viewport CSS pixels, LLP 1043.000 D8),
 * 19 = media (UTF-8 event name, newline, payload; numeric times in seconds),
 * 21 = select (formats + newline + mixed 0/1 + newline + unavailable + newline + link);
 * 22 = refresh (the platform's pull-to-refresh control fired; no payload);
 * 67 = pinch, 68 = pinchrelease (UTF-8 scale,clientX,clientY).
 * 28 = panrelease (UTF-8 vx,vy; px/s, once when a pan that began ends; a
 *      cancelled contact releases at 0,0; LLP 1057 §10.6);
 * 29 = pointerdown, 30 = pointerup, 31 = pointermove, 65 = pointercancel (UTF-8
 *      offsetX,offsetY,button,buttons,pressure,pointerType,pointerId,clientX,clientY:
 *      content-box CSS px, DOM's button and buttons bits, 0 to 1, mouse|pen|touch, then
 *      the viewport point; LLP 1056 §3 stage 3, LLP 1094 D11);
 * 40 = a text field's input, 41 its change, 42 its select (UTF-8
 *      start,end,direction,text: UTF-16 offsets, forward|backward|none, then
 *      the whole value verbatim; x2apps codeedit #2);
 * 48 = range replacement input (same payload as 40, inputType insertReplacementText);
 * 49 = close (dialog); 50 = toggle: UTF-8 oldState,newState (open or closed).
 * 61 = swipeleft (no payload; the mirror of 12); 62 = scrolldragstart (no payload);
 * 63 = scrolldragend: UTF-8 velocityX,velocityY[,targetLeft,targetTop]: UIKit's
 *      release velocity in points (CSS px) per millisecond, positive as
 *      scrollLeft/scrollTop grow, and where the momentum will rest, when known.
 * 6 = key (keydown), 43 = keyup and 44 = keycapture: UTF-8 chord (`Shift+Meta+b`),
 *      optionally newline, KeyboardEvent.code (`KeyB`, "" unknown), newline,
 *      true|false for repeat, and optionally newline, true|false for isComposing;
 * 46 = focusin, 47 = focusout: UTF-8 `<target byte length>:<target id>`
 *      then `0` (no relatedTarget) or `1<related id>`;
 * 64 = host look states (UTF-8 bits: 1 hover, 2 focus-visible); presentation only.
 * 66 = swipe (no payload; the platform's discrete swipe in the node's
 *      `swipe-flick` direction, LLP 1057.001 §8).
 * any other kind is refused with an error batch.
 * A kind with its high bit set (0x80000000) is that kind's event, marked as a
 * person's act: a host sets the bit only where only a person can begin the
 * event. Kind 0x7FFFFFFF with the bit set (0xFFFFFFFF, no payload, any view)
 * ends such an act once its work has landed (LLP 1123 D6).
 * Format lists are space-separated command tokens. Link keeps the remaining bytes.
 * A change's text, key's name, or guest message is the payload in the input
 * buffer's first len bytes. */
uint32_t exact_dispatch(ExactRuntime rt, uint32_t view, uint32_t kind, size_t len, double now_ms);
/* A scroll container the presenter shows (page 0, or 1 for the page) now
 * stands at left, top CSS px (scrollLeft, scrollTop), handler or not: what
 * frame() and measure() subtract from the kernel's scroll-free box, so an
 * action reads the box where the viewer sees it (LLP 1051.000 D1). No batch.
 * Page 2 consumes a collection mailbox: top is the main-axis offset; exact_in
 * holds the snapshot revision and scroll sequence as two LE uint64_t words.
 * It updates collection geometry without feedback, retirement or a batch. */
void exact_scrolled(ExactRuntime rt, uint32_t page, uint32_t view, double left, double top);
/* An inline run's shaped fragments, united in viewport coordinates. Called
 * synchronously on the runtime owner; UI work is served on main. */
typedef struct { double x, y, width, height; uint32_t available; } ExactInlineFrame;
typedef ExactInlineFrame (*ExactInlineFrameFn)(void *ctx, uint32_t view);
typedef ExactInlineFrame (*ExactRangeFrameFn)(void *ctx, uint32_t view, uint32_t start, uint32_t end);
/* Writes scrollLeft, scrollTop, scrollWidth, scrollHeight, clientWidth and
 * clientHeight in CSS pixels. Returns zero when the textarea is unavailable. */
typedef uint32_t (*ExactScrollMetricsFn)(void *ctx, uint32_t view, double *six);
void exact_set_text_geometry(ExactRuntime rt, ExactInlineFrameFn read, ExactRangeFrameFn range, ExactScrollMetricsFn metrics, void *ctx);
/* A textarea's decorations (LLP 1114.007): UTF-8 JSON {record, current, styles} in,
 * {provisional, spans, styles} out, valid until the next call on this thread; null when
 * the request does not parse. */
const uint8_t *exact_field_decorations(const uint8_t *input, size_t len, size_t *count);
/* Open top-layer views in back-to-front order, with viewport x/y/width/height
 * in four doubles per id: where the host shows each, a block's root by its
 * block's rectangle (the root sits in it by its own frame) and any other view
 * by its border box, before its own CSS transform, which the runner applies.
 * Structural reads use their actual presentation. `modal` is the index of
 * the first view of the frontmost modal presentation, or UINT32_MAX while
 * none is open: it and the views after it are live, and the views before it
 * and the page are inert behind it. `clips` is null or four viewport
 * x/y/width/height doubles per id; NaN at x means no clip for that entry.
 * A clip bounds hits and visibility without changing the frame's mapping.
 * `backdrop` is null or eight viewport doubles: x/y/width/height bounds of
 * the front modal's input-accepting backdrop, attributed to `backdrop_view`,
 * then an excluded rectangle (NaN at x means no exclusion).
 * Its hit region is independent of the content's clip and pointer events. */
void exact_top_layer(ExactRuntime rt, const uint32_t *views, const double *rects, const double *clips, uint32_t count, uint32_t modal, uint32_t backdrop_view, const double *backdrop);
/* Versioned LE collection feedback in exact_in. */
uint32_t exact_collection_feedback(ExactRuntime rt, size_t len, double now_ms);
/* Laid-out fixed sibling extent, side 0 (lead) or 1 (trail). Counts come
 * from the snapshot's fixed roots. NaN when the geometry is unavailable. */
double exact_collection_fixed_size(ExactRuntime rt, uint32_t view, uint32_t lead, uint32_t trail, uint32_t side);
/* Read a local row-root snap without mounting views; NaN when absent.
 * Positions are the snapport start along the list axis, in its border box;
 * minimum and maximum bound them. distance is the nearest mounted target's distance, infinity when absent. */
double exact_collection_snap(ExactRuntime rt, uint32_t view, double proposed, double port, double minimum, double maximum, double distance);
/* The first position past release toward rest an unmounted row root with
 * scroll-snap-stop: always holds a snap at, in exact_collection_snap's
 * coordinates; NaN when none within 256 rows of the release. */
double exact_collection_snap_stop(ExactRuntime rt, uint32_t view, double release, double rest, double port, double minimum, double maximum);
/* The agent's tap <list> into <key> (LLP 1070.000): "key\nblock\ninline" in
   exact_in; returns the ordinary batch. */
uint32_t exact_into_view(ExactRuntime rt, uint32_t view, size_t len);
/* What UIKit covers of a virtualized list's port at its start and end, in
   points: a row the runner aligns (scrollIntoView, a focus) lands clear of it. */
void exact_list_covered(ExactRuntime rt, uint32_t view, double start, double end);
/* Property: 0 translate, 1 scale, 2 rotate, 3 opacity. Begin replies with a
 * hold op {token:decimal-string,x,y}. Tokens belong to this runtime incarnation.
 * Check liveness before an authored action; final update, action, then end. */
/* Authored header binding, generational keys and live Height token. A sample's
 * at_ms is the input's own time, carried onto the clock from where the drag
 * began; the release velocity reads it and now_ms moves the clock. */
uint32_t exact_height_drag_begin(ExactRuntime rt, uint64_t handle_key, uint64_t target_key, double now_ms);
uint32_t exact_height_drag_update(ExactRuntime rt, uint64_t token, double height, double now_ms, double at_ms);
/* The release velocity is the engine's, over the heights shown (LLP 1057.001 §3). */
uint32_t exact_height_drag_release(ExactRuntime rt, uint64_t token, double height, double now_ms, double at_ms);
uint32_t exact_transform_motion(uint32_t rt, uint32_t len);
/* Arrange (reorderFor / reorderdrop, LLP 1041 §8.5): the platform recognizes
 * the contact on the handle view. scroll_top is the List's actual offset as
 * its collection feedback reports it; dy the pointer's downward travel since
 * recognition, points; inside whether the pointer is in the List's port.
 * Every reply carries {"op":"reorder","token":decimal-string,"list","wrapper",
 * "phase":"active"|"settling"|"finished"|"refused","dispatched"}; a later
 * batch may carry "settling" (a receipt ended the contact) or "finished"
 * (the source settled: release the handle's interaction pin). */
uint32_t exact_reorder_begin(ExactRuntime rt, uint32_t handle, double scroll_top, double now_ms);
uint32_t exact_reorder_move(ExactRuntime rt, uint64_t token, double dy, double scroll_top, uint32_t inside, double now_ms);
uint32_t exact_reorder_end(ExactRuntime rt, uint64_t token, uint32_t drop, double dy, double scroll_top, uint32_t inside, double velocity, double now_ms);
/* Dropping across lists (reorderGroup, LLP 1094 D5-D9). A grouped grip lifts
 * with group_begin: ghost nonzero when the host draws the row in its top
 * layer (the runner then hides the row itself until group_finish); zero for
 * a key's or custom action's session. move_into hands the ghost centre's y in
 * target's (a grouped list view) content, at target_scroll_top as its
 * collection feedback reports it; inside zero (the centre in no grouped
 * port) keeps the certified gap. step: 1 earlier, 2 later, 3 the previous
 * grouped list, 4 the next. group_end drops into the session's target
 * (1), cancels (0), or accepts the native list's final position (2, one
 * little-endian u32 successor view in the input buffer, zero at the end).
 * A holding drop ignores a cancel. Every reply, and
 * every later batch that changes it, carries {"op":"reorder","group":true,
 * "token","list","wrapper","phase":"active"|"holding"|"cancelling"|
 * "settling"|"finished"|"refused","dispatched","ending":null|"landed"|"gone"|
 * "timeout","target","row"}: row is the wrapper that holds the dragged row
 * now, where a ghost lands. A new lift is refused until group_finish. */
uint32_t exact_reorder_group_begin(ExactRuntime rt, uint32_t handle, double scroll_top, uint32_t ghost, double now_ms);
uint32_t exact_reorder_move_into(ExactRuntime rt, uint64_t token, uint32_t target, double content_y, double target_scroll_top, uint32_t inside, double now_ms);
uint32_t exact_reorder_step(ExactRuntime rt, uint64_t token, uint32_t step, double now_ms);
uint32_t exact_reorder_group_end(ExactRuntime rt, uint64_t token, uint32_t drop, double now_ms);
uint32_t exact_reorder_group_finish(ExactRuntime rt, uint64_t token, double now_ms);
uint32_t exact_hold_begin(ExactRuntime rt, uint32_t view, uint32_t property, double now_ms);
uint32_t exact_has_hold(ExactRuntime rt, uint64_t token);
/* A scroller marked `scrollTimeline` (the page, for page 1) now stands at
 * left, top CSS px: the scroll and view timelines it drives, presented. */
uint32_t exact_timeline_scrolled(ExactRuntime rt, uint32_t page, uint32_t view, double left, double top);
/* at_ms: when the input was sampled, as for a height drag. */
uint32_t exact_hold_update(ExactRuntime rt, uint64_t token, double x, double y, double now_ms, double at_ms);
/* cancel: 0 releases at vx, vy; 1 cancels; 2 releases at the velocity the
 * engine measured over the hold's values (LLP 1057.001 §3), read at at_ms. */
uint32_t exact_hold_end(ExactRuntime rt, uint64_t token, uint32_t cancel, double vx, double vy, double now_ms, double at_ms);
/* A recognition threshold exact2 defines itself: 0 the swipe knee, 1 its
 * resistance, 2 the leading edge a swipe yields, 3 the drag slop (LLP 1057.001 §3). */
double exact_gesture_constant(uint32_t which);
/* A route's header as its bar shows it (LLP 1115.001 D11): the kernel's rule
 * (kernel/src/bars.rs), which the Android host reads from the kernel's own
 * tree, over this host's mirror of the route. words: the route, then its first
 * child's subtree, in preorder, two words a node: its facts and the count of
 * its children. Facts: 1 a heading (a text whose role is heading), 2 an
 * input type="search", 4 a tablist, 8 it hears press, 16 a button that opens a
 * popover, 32 its id is the stack's Back control's, 64 a header, 128
 * display: none, 256 a route that says navigationBar="none", 1 << 21 CSS
 * visibility hides the node and its contents; a heading's
 * aria-level (1 to 6, else 0) shifted left 16. flags: 1 the platform's own Back
 * stands for the Back control on this route, 2 the header as the bar is
 * projected from it (none for a route that says no bar, or a hidden header).
 * Writes to out, naming nodes by their place in words: the header, one more
 * than the heading (0: none), its level, one more than the pressable around
 * the heading, the search field and the tablist (0: none), then the counts of
 * leading items, trailing items, buttons and unseen buttons. The four lists
 * follow those ten words in order. Returns the count written; 0 for a route
 * that is not header-shaped, or an answer longer than cap. No runtime. */
uint32_t exact_header_shape(const uint32_t *words, size_t count, uint32_t flags, uint32_t *out, size_t cap);
/* What a route shows of the platform's bar (LLP 1115.000 D5.2): 0 its header,
 * 1 the platform's Back alone, 2 nothing. facts: 1 the route says
 * navigationBar="none", 2 its header is the bar's, 4 it is pushed, 8 the
 * platform's bar has a Back button. */
uint32_t exact_route_bar(uint32_t facts);
/* LLP 1013.001 D1: the ::view-transition-new (exit 0) or ::view-transition-old
 * (exit 1) part route `view` declares, posed for a box width by height points,
 * as JSON in exact_out: {"seconds", "poses": [[opacity, x, y, scale, degrees],
 * ...]} at even steps, each about the box's centre, no pose for `none`; `null`
 * where it declares none or may play none (a sheet, a zoom). Returns its length. */
uint32_t exact_route_part(ExactRuntime rt, uint32_t view, uint32_t exit, double width, double height);
/* The pan contact's release velocity where the platform measures none (AppKit,
 * the iOS agent's recognized contact; LLP 1057 §10.6, 1057.001 §3): the engine's
 * tracker, one per runtime. A sample is the pointer in viewport CSS px at t
 * seconds (any monotonic origin, e.g. NSEvent.timestamp); nonzero first starts
 * a contact. Returns 1 taken, 0 refused (non-finite; a first still resets). */
uint32_t exact_pan_sample(ExactRuntime rt, uint32_t first, double x, double y, double t);
/* The velocity along axis (0 x, 1 y) at t seconds, px/s: 0 with fewer than two
 * samples in the window, for a non-finite t, another axis, or a dead runtime. */
double exact_pan_velocity(ExactRuntime rt, uint32_t axis, double t);
/* The same tracker over samples the host holds, for a contact outside any
 * runtime (the frame-health card): count samples, 3 * count values at samples,
 * each t, x, y, oldest first. Of those finite and in time order it keeps the
 * newest 16. Writes the velocity at now, units per second, to out[0] (x) and
 * out[1] (y); 0 as above. No runtime. */
void exact_velocity(const double *samples, size_t count, double now, double *out);
/* The runner's clock: timers. Nonzero until_request stops after a timer that
 * sends, the clock at its due time (an agent's jump; the wall clock passes 0). */
/* Timer waits: mode 0 declares support, 1 admits, 2 runs frame tasks. */
uint32_t exact_timer_waits(ExactRuntime rt, uint32_t kinds, double cutoff, uint32_t mode);
/* Delegate ordinary live timers to per-task native timers. Batches carry
 * nativeTimers with each instance's original deadline, interval and tolerance. */
uint32_t exact_native_timers(ExactRuntime rt, uint32_t enabled);
/* Nonzero: a list row that leaves its list's window is rebound to the item
 * the window needs next (LLP 1078), in this runtime and every later boot.
 * Each of its views is said `renew` before its props and style: the
 * presenter drops what it keeps by view, as a new view has none of it. */
uint32_t exact_row_reuse(ExactRuntime rt, uint32_t on);
/* The modes of subsequent boots: bit 0 omits layout-only boxes inside quiet collection rows (LLP 1171 D4),
 * bit 1 is retired (every boot lays out by LLP 1123's content owners), bit 2 marks person acts,
 * bit 3 selects binary batch wire encoding, and bits 4–5 mark a cold background tool call or control press. */
uint32_t exact_launch_modes(ExactRuntime rt, uint32_t bits);
/* Deliver only this timer instance. A cancelled generation cannot fire a replacement. */
uint32_t exact_fire_native_timer(ExactRuntime rt, uint32_t index, uint64_t generation, double now_ms);
uint32_t exact_advance(ExactRuntime rt, double now_ms, uint32_t mode);
/* @ref LLP 1073 D5: a presented display frame — timers due by now_ms, then
 * every frame task once at it. The batch says "frames" while one wants it. */
uint32_t exact_frame(ExactRuntime rt, double now_ms);
/* Frame tasks after timer admission, preserving the presentation target. */
uint32_t exact_admitted_frame(ExactRuntime rt, double target_ms, double wall_ms);
/* @ref LLP 1003.001 D5: exact_frame at the target now_ms, the wall at wall_ms
 * stopping the motion engine's input clock. */
uint32_t exact_frame_at(ExactRuntime rt, double now_ms, double wall_ms);
/* @ref LLP 1003.001 D7: nonzero, motion a commit begins waits for the first
 * presented frame, in every host booted after; zero at the agent's takeover,
 * where what waits starts at at_ms. Returns the batch's length. */
uint32_t exact_start_on_frame(ExactRuntime rt, uint32_t on, double at_ms);
/* @ref LLP 1072 §3.5: the views prepared off screen and not yet revealed;
 * motion a commit began on them starts at the first frame after they leave
 * the list. Count 0 reveals them all. */
void exact_unshown(ExactRuntime rt, const uint32_t *views, uint32_t count);
/* Whether the display drives frame tasks: exact_frame turns it on; 0 when the
 * agent's clock takes over, whose advances then fire virtual frames. */
uint32_t exact_present_frames(ExactRuntime rt, uint32_t on);
/// The presenter's clock owns time (`wall`, milliseconds in the runner's
/// domain), or the agent's seekable one does (NULL): the timers RFC, D1.
typedef double (*ExactWallFn)(void);
uint32_t exact_set_live_clock(ExactRuntime rt, ExactWallFn wall);
/* Input: name alone clears; name NUL JSON publishes a current record. */
uint32_t exact_surface_record(ExactRuntime rt, size_t len);
/* @ref LLP 1027.000.000: the date — Unix ms at clock zero, minutes east of UTC. */
uint32_t exact_set_time(ExactRuntime rt, double epoch_at_zero, double utc_offset);
/* The date the next boot or candidate settles under, told before it; the
 * running runner is not told. A date that does not validate is ignored. */
uint32_t exact_set_launch_time(ExactRuntime rt, double epoch_at_zero, double utc_offset);
/* Where the viewer is, as exact_set_place's input (locale NUL timeZone NUL
 * seed, then optionally NUL formatLocale), for the next boot or candidate; the running runner is not told.
 * Returns zero when accepted, otherwise an error batch length; keeps the last valid fact. */
uint32_t exact_set_launch_place(ExactRuntime rt, size_t len);
/* Window name (UTF-8) and rooted launch (LLP 1030.004 D2). An optional JSON object
 * of window state follows the name for a restoration before boot. No archive leaves
 * any previously supplied state in place. */
uint32_t exact_set_launch_window(ExactRuntime rt, size_t name, uint32_t rooted, size_t archive);
/* The platform's layout direction for every boot from here, where it governs
 * a direction the author left unsaid (AppKit's process direction): 0 left to
 * right, 1 right to left, anything else the strings table's. Not a batch. */
uint32_t exact_set_launch_direction(ExactRuntime rt, uint32_t direction);
/* LLP 1060.000 D3: whether text whose direction is unsaid takes each
 * paragraph's base direction from its first strong character, as AppKit's
 * natural writing direction does (`on` nonzero), for every boot from here.
 * Not a batch. */
uint32_t exact_set_natural_text(ExactRuntime rt, uint32_t on);
/* Beside the date: the locale and IANA time zone, as locale NUL timeZone input,
 * then optionally NUL seed NUL formatLocale. */
uint32_t exact_set_place(ExactRuntime rt, size_t len);
/* @ref LLP 1126.001 WP9: declare the packaged arm before boot, then deliver
 * its source snapshots or send completions through the input buffer. */
void exact_link_activities(ExactRuntime rt);
uint32_t exact_activities(ExactRuntime rt, size_t len);
/* @ref LLP 1125 D6-D8: a MIDI message, JSON in the input buffer: the MIDI
 * arm's {"ports":…} or {"messages":…}, or the agent's `prefer midi` and
 * `tap midi`. Returns the batch length. */
uint32_t exact_midi(ExactRuntime rt, size_t len);
/* @ref LLP 1124 D7, LLP 1103 D5a: `prefer extension` or `release source`. */
uint32_t exact_extension(ExactRuntime rt, size_t len);
/* A module event the platform reported (LLP 1133.004 D6): {"extension",
 * "event", "args", "activation"} in the input buffer; the batch's length. */
uint32_t exact_module_event(ExactRuntime rt, size_t len);
/* @ref LLP 1133.001 D4: the extensions the app's module composes, one name a
 * line in the input buffer: the runner sends their names to the module. A
 * line `agent <name>` is an implementation bound under the agent, which
 * answers an interface that is its own substitute (LLP 1133.006 D8).
 * A first line "view-bindings tag.prop ..." subscribes to those committed visible
 * track bindings. The installed ExactAppCallFn receives each JSON snapshot with
 * a null slot. Ordinary package calls always have a reply slot. */
void exact_bind_extensions(ExactRuntime rt, size_t len);
/* @ref LLP 1133.019 D11 item 1: an `img` source of a package's scheme, in the
 * input buffer, admitted as a read: the output is {"extension","scheme",
 * "agent","owned"?} to ask that extension's implementation for the picture,
 * {"error","message"} for an unresolved image, or empty for a source of no
 * package's scheme. Never raises a ticket. count is 0 to recheck admission
 * without counting another draw, 1 for a view/source admission attempt. */
uint32_t exact_picture(ExactRuntime rt, size_t len, uint8_t count);
/* @ref LLP 1121 D5: app modes, `axis=value` pins comma-separated (the agent's `prefer mode`); a leading `?` only checks them. */
uint32_t exact_set_mode(ExactRuntime rt, size_t len);
/* @ref LLP 1121 D13, stage 4: a live design batch or snapshot frame from the dev
 * stream (JSON), applied in place; the batch says `live`: applied, stale,
 * structure or refused. Development builds only. */
uint32_t exact_design_rows(ExactRuntime rt, size_t len);
/* @ref LLP 1121 D12, stage 5: the binding core. A request
 * `{"view": id, "names": [token, …]}` (view 0: the session's root) in the
 * input buffer; answers `{"inputs": "…", "colors": {token: colour|null}}`,
 * UTF-8 in exact_out, each colour as a row crosses it, null for a name the
 * plan lacks or a value that is no colour (the binding keeps its fallback).
 * `inputs` moves when anything the answer read does. A view that is not live,
 * or names that are not strings, answer {"error"}. Not a batch. */
uint32_t exact_forma(ExactRuntime rt, size_t len);
/* The design digest the running app runs (its plan's, or the live table's
 * applied since), UTF-8 in exact_out, length 0 before boot. Not a batch. */
uint32_t exact_design_digest(ExactRuntime rt);
/* The running plan's digest, UTF-8 in exact_out, length 0 before boot. */
uint32_t exact_plan_digest(ExactRuntime rt);
/* @ref LLP 1061 D4, LLP 1069.000 D1: the user's display preferences, told
 * after boot and on each change — bit 0 reduced motion, bit 1 reduced
 * transparency, bit 2 contrast more, bit 3 contrast less, bit 4 a dark system;
 * bits 5–10 input/gamut/range (runner/src/viewport.rs), bits 11–13 display mode
 * (LLP 1039 D7): 0 standalone, 1 browser, 2 fullscreen, 3 minimal-ui,
 * 4 window-controls-overlay, 5 picture-in-picture, 6 tabbed. */
uint32_t exact_set_preferences(ExactRuntime rt, uint32_t bits);
/* @ref LLP 1069.000 D2: the page's facts, told after boot and on each change —
 * bit 0 hidden, bit 1 offline, bit 2 a share sheet. */
uint32_t exact_set_page(ExactRuntime rt, uint32_t bits);
/* @ref LLP 1069.000 D6: `prefer presented` — 0 holds exactPage().presented
 * false, 1 true, any other value gives it back to the host. */
uint32_t exact_prefer_presented(ExactRuntime rt, uint32_t value);
/* 1 when the running plan reads `onLine`, and before boot: only then does
 * the host watch the network. */
uint32_t exact_reads_on_line(ExactRuntime rt);
/* @ref LLP 1069.000 D3: the root font size `rem` follows, in points. */
uint32_t exact_set_root_font_size(ExactRuntime rt, double px);
/* @ref LLP 1115 D6, LLP 1115.000 D13.4: whether a confirmation's rows are an
 * alert's (explanatory text, one cancel, at most three buttons): 1 or 0. The
 * kernel's rule, which lowering and the Linux host read too; needs no runtime. */
uint32_t exact_confirmation_is_alert(uint32_t texts, uint32_t actions, uint32_t cancels);
/* @ref LLP 1115.000 D10.3: the display's scale, device pixels a point, which a
 * hairline (`-exact-hairline`) is one device pixel of; told after boot and when
 * the view moves to another display. */
uint32_t exact_set_display_scale(ExactRuntime rt, double scale);
/* @ref LLP 1039: re-answer viewport facts and relayout in the same batch. */
/* LLP 1079 D1: runtimes booted from now count each plan site's work for perf
 * from the first ask, exact_measure_work, not from boot (a release build's
 * choice). exact_measure_work starts this runtime's count; returns 0. */
void exact_measure_work_later(void);
uint32_t exact_measure_work(ExactRuntime rt);
uint32_t exact_resize(ExactRuntime rt, float width, float height);
/* A placement root's resolved margins and its width's authorship (LLP 1126.001 WP10): exact_out
 * holds JSON [margin left, top, right, bottom, authored width 0|1, minimum border-box width] with no batch around it, or
 * {"error": …}; returns its length. */
uint32_t exact_placement_box(ExactRuntime rt, uint32_t view);
/* Opaque row key in the input buffer; UINT32_MAX means absent. */
uint32_t exact_list_index(ExactRuntime rt, uint32_t view, uint32_t len);
/* Two concatenated UTF-8 keys in input. Fixed side: 0 lead, 1 trail, UINT32_MAX row.
   Empty first key with no fixed side selects all text.
   Returns raw UTF-8 bytes, not a batch. Positions use UTF-16 offsets. */
uint32_t exact_list_text(ExactRuntime rt, uint32_t view, uint32_t first_len,
                        uint32_t len, uint32_t first_paragraph, uint32_t first_offset,
                        uint32_t last_paragraph, uint32_t last_offset,
                        uint32_t first_fixed, uint32_t last_fixed);
/* The safe-area insets (points) under viewport-fit=cover — what
 * env(safe-area-inset-*) resolves to; zero when the layout viewport is the
 * safe area itself. A change re-sends the style of every node that reads
 * them and lays out again. */
uint32_t exact_insets(ExactRuntime rt, float top, float right, float bottom, float left);
/* @ref LLP 1123 D10: the layout regions' insets (points) from the layout
 * viewport, what env(-exact-<region>-inset-<edge>) resolves to: count is 20,
 * five regions (safe area with corner adaptation, layout margins, layout
 * margins with corner adaptation, readable content, readable content with
 * corner adaptation) of top, right, bottom, left each; or 0, when every
 * region is the safe area. A change re-sends the style of every node that
 * reads the environment and lays out again. */
uint32_t exact_regions(ExactRuntime rt, const float *insets, uint32_t count);
/* The title-bar area beside the window's controls (points, from the layout
 * viewport), what env(titlebar-area-x|y|width|height) resolves to (Window
 * Controls Overlay): count is 4, x, y, width, height (all zero while the area
 * is hidden), or 0, when the window gives none and each variable is undefined.
 * A change re-sends the style of every node that reads the environment and
 * lays out again. */
uint32_t exact_titlebar_area(ExactRuntime rt, const float *rect, uint32_t count);
/* @ref LLP 1075.003 §9.11: the window's own size (points), whatever is
 * presented in it — what every viewport unit (vw, vh, vmin, vmax and kin) resolves against
 * everywhere, root and every sheet, never a sheet's viewport (exact_segments
 * sends the window's segment grid too, its tops and lefts; a keyboard ends the
 * segments with the viewport, LLP 1078). A nonpositive size clears it. */
uint32_t exact_screen(ExactRuntime rt, float width, float height);
/* What changed of the view at once, from the input buffer's first len bytes,
 * little-endian 32-bit words: a mask of what is given (1 the window's size,
 * 2 the safe-area insets, 4 the layout regions, 8 the viewport, 16 the
 * segments' rects, 32 the keyboard, 64 native blocks), the window's width and height
 * (nonpositive clears it), the insets top, right, bottom, left, the
 * viewport's width and height, the regions' count (20 or 0) and their insets,
 * then, with 16, the rects' count and each rect's x y w h, on the grid
 * exact_segments set, then, with 32, the software keyboard's overlap with the
 * viewport (exactViewport().keyboardHeight), then, with 128, the window's
 * aspect-fit guide for the first root (LLP 1123 D16), its x, y, width and
 * height in the view's points, a zero size clearing it, then, with 256 (never
 * with 64 or 128), a preferences word whose display mode and full screen
 * commit with the size, without a resize where no size is given or it is the
 * viewport's, or, "refused", not at all (LLP 1039 D7), then, with 64, block,
 * placement and owner update records as exact_host_covers kinds 4, 5, 6,
 * 7, 13 and 21, each update checked and applied as exact_host_covers does.
 * The call is exact_screen, exact_insets, exact_regions, exact_resize and a
 * keyboard's segment extents in one batch under one layout. A call the runtime
 * refuses, such as one with rects off the grid or not finite, is "refused" and
 * changes nothing, except that the blocks (64) or the aspect-fit guide (128)
 * it had applied stay. */
uint32_t exact_view(ExactRuntime rt, size_t len);
/* @ref LLP 1078 D4: the device's posture (0 continuous, 1 folded) and the
 * viewport segments a fold makes — cols × rows rects, row-major, each
 * x y w h as four little-endian floats in the input buffer (count rects;
 * none for 1 × 1). Sets the kernel's env(viewport-segment-*) grid and
 * exactViewport's three fields in one batch, as exact_resize sets the
 * viewport and preferences together. */
uint32_t exact_segments(ExactRuntime rt, uint32_t posture, uint32_t cols, uint32_t rows, uint32_t count);
/* The presenter's appearance (nonzero: dark), which a light-dark() colour
 * under paint motion resolves by; a change transitions it (LLP 1062). */
uint32_t exact_scheme(ExactRuntime rt, uint32_t dark);
/* One view's appearance (nonzero: dark), where the presenter finds it
 * differs from the session's: its node's light-dark() colours resolve by it
 * (LLP 1062). */
uint32_t exact_view_scheme(ExactRuntime rt, uint32_t view, uint32_t dark);
/** LLP 1095 D1: every colour reference the presenter should resolve, as JSON
 *  `[[kind, id, "name"], …]` in the output buffer; returns its length. */
uint32_t exact_color_references(ExactRuntime rt);
/** LLP 1095 D1: what the presenter resolved them to, as LE records in the
 *  input buffer (u8 kind, u8 dark, u16 id, u8 r, g, b, a); returns the
 *  batch's length. */
uint32_t exact_colors(ExactRuntime rt, size_t len);
uint32_t exact_tick(ExactRuntime rt, double now_ms);      /* a motion frame, only while "motion" is true */
uint32_t exact_tick_at(ExactRuntime rt, double now_ms, double frame_ms); /* LLP 1003.001 D5: for the frame presented at frame_ms */
/* An image node loaded: its bitmap's pixel counts, taken one-for-one as
 * points (never divided by the backing scale — a 2× asset is not half its
 * pixels wide, as on the web); a width or height ≤ 0 clears it (the load
 * failed, or the source was removed). Lays out again; the batch carries
 * every frame that moved. */
/* The input buffer's first len bytes are LE records of
 * (uint32 view, float width, float height), applied under one layout. */
uint32_t exact_intrinsics(ExactRuntime rt, size_t len);
/* What native containers cover of boxes (LLP 1075.003 §3.5) under one
 * layout: LE records of (uint32 view, uint32 kind — 0 clears, 1 edges,
 * 2 whole — float top, right, bottom, left). Edges add to the box's
 * padding; a whole box is laid out as display: none. Kind 4 gives a block:
 * float width, height, width policy, height policy, then a u32 tactic
 * (28 bytes): four two-bit side indices, top/right/bottom/left, low first;
 * identity is 228. Kind 5 takes it back (24 bytes). Kind 6 places a host
 * block: float x, y, width, height, uint32 holding view, then float content
 * scroll offsets x and y (36 bytes including view and kind). Kind 13 uses
 * the same record for a scrollport, including at offset zero; kind 6 ignores
 * the offset. Kind 7 forgets either placement. Kind 10 is a cells
 * list's rows' cell margin (LLP 1138: float left, right, then two unused),
 * 11 clears it. Kind 14 shows a split's `navigationSplit="placeholder"` box
 * and kind 15 hides it again (LLP 1116.006 D2; the floats unused). Kind 21
 * is a content owner's update (LLP 1123 D2): after the view and the kind, a
 * uint32 byte length, then the update as the kernel's `OwnerUpdate::encode`
 * writes it, applied after the call's blocks. Every update is checked
 * before the call changes anything: one that is malformed or that the
 * kernel refuses, or two for one owner, refuses the call; an update whose
 * view's block the kernel refuses is not applied, and one whose view is
 * gone is not applied and is the batch's error. An update for a view with
 * no block holds its keyboard against no bounds, so it occupies nothing.
 * Kind 29 is the session's update (LLP 1123 D2): the view unused, then as
 * kind 21 its length and the update as the kernel's `SessionUpdate::encode`
 * writes it, checked with the call's owner updates; two in one call refuse it.
 * Kind 23 says how a split shows a block's route against its stack's top
 * (LLP 1127 D8): float 1 beside it, live (the split's list column beside
 * its detail), 2 under a pane over it, not live (the detail under the list
 * that overlays it, the columns under a sheet), 3 hidden though its stack
 * selects it (a split's detail the router keeps behind the folded list, LLP
 * 1127 D12), which holds no lock, 0 in its stack; then three
 * unused. Kind 24 gives a column header its track width in the first float.
 * NaN restores automatic sizing. Kind 27 says whether a given block is a
 * navigation bar's item (LLP 1141.004 D3): float 1 for one, 0 for none; then
 * three unused. Kind 30 is a box a native bar replaces in place: float its
 * height, then three unused. Kind 31 reports the grouped card's left inset,
 * the cell's left and right margins, and the measured cell width, all floats;
 * kind 9 clears them. */
uint32_t exact_host_covers(ExactRuntime rt, size_t len);
/* What a block's root would measure in another block (a popover's
 * position-area option, LLP 1021 D2): each axis a length and a policy as
 * exact_host_covers' kind 4 takes them (0 size, 1 maximum, 2 fit, 3 a
 * position-area's region, 4 a pane's border box, 5 the axis a container
 * sizes to the content, 6 stretch an automatic root). The used width and height, the border box's
 * width and height, then the margins (top, right, bottom, left) as the layout
 * resolved them, eight LE floats in the output buffer, and 32; 0 when refused.
 * The tactic uses kind 4's side permutation.
 * Not a batch: nothing is laid out, published or sent. */
uint32_t exact_measure_block(ExactRuntime rt, uint32_t view, float width, float height, uint32_t width_policy, uint32_t height_policy, uint32_t tactic);
/* A number that moves whenever exact_measure_block could answer otherwise
 * (a commit that changed something, a layout, a reset): a host keeps a
 * measure while it stands. Not a batch. */
uint64_t exact_layout_stamp(ExactRuntime rt);
/* A select's options (LLP 1069.001 D5), JSON in the output buffer, not a
 * batch: {"options":[{"value","label","disabled"}],"chosen":index|null}. */
uint32_t exact_select_options(ExactRuntime rt, uint32_t view);
/* A radio's group (x2apps survey #2), JSON in the output buffer, not a batch:
 * {"group":[view...],"next":view|null,"previous":view|null} — the radios of its
 * name in tree order, and the enabled radio ArrowDown/ArrowUp moves the check to. */
uint32_t exact_radio_group(ExactRuntime rt, uint32_t view);
/* A member of a painted radiogroup, tablist or menu (LLP 1166.000 D2), JSON in the
 * output buffer, not a batch: {"stop":null|{"group":view,"role":name,"held":bool,
 * "order":[view...]},"step":null|{"group":view,"role":name,"to":[view...],"press":bool}},
 * or null when both parts are. The key (DOM's `key`) is the input buffer's first
 * `len` bytes, none when 0; `focused` is the view that has the focus, or 0. Each
 * list is in the order the kernel tries it. `stop`: the group's Tab stop is the
 * first of `order` the host can focus (while a member has the focus, `held`: the
 * first, whatever it can); null for a group that sets none (a menu, whose members
 * keep the host's own Tab rule) and for a view that is no member. `step`: the key
 * moves to the first of `to` the host can focus, `press` saying whether to press
 * it; with none, the key is consumed where it is; null for no key or one that is
 * not the group's. */
uint32_t exact_role_keys(ExactRuntime rt, uint32_t view, uint32_t focused, size_t len);
/* The runner's answer for the stack whose root route is `view` (LLP 1115.002 D4, LLP 1127 D1), JSON in the
 * output buffer, not a batch: {"asked":bool,"placeholder":view|null,"list":view|null,"grid":bool,
 * "width":number|null,"rows":[[route,row]...],"locations":[[route,url]...],"current":view|null}: whether
 * the root route asks for the split (LLP 1127 D1), the route's own placeholder box, which the split shows
 * while nothing is selected, the list whose row pushes, whether that list is written as a grid of columns,
 * the list column's width where `navigationSplit` names one, each route above the
 * root that is a row's detail with that row, each route above the root with its
 * location, and the current row. null for a view that is
 * no route, for a root route presented as a sheet (`modal`, `fullscreen`) or saying "none", and for one
 * that does not ask and has no list whose rows push, nor an eligible `retained` list. Each host admits a split from the answer by its own
 * rule (LLP 1127 D22): the Mac where `asked` or where `list` is found, an iPad outside a tab where `asked` or
 * where `list` is found and is no `grid` (D19). */
/* `retained` is a previous list to keep while empty and still eligible, or 0; `results` is a subtree excluded from
 * the list search, or 0. */
uint32_t exact_stack_split(ExactRuntime rt, uint32_t view, uint32_t retained, uint32_t results);
/* Whether the press of `view` writes the router (LLP 1127 D16), a fact of the plan at the view's site, not a
 * batch: 1 where it does, 0 where it does not, 2 for a view that hears no press or a runtime that refuses the
 * call (gone, or busy). Read before the press is dispatched, it answers for a press that then removes or
 * recycles its view. */
uint32_t exact_press_writes_router(ExactRuntime rt, uint32_t view);
/* A button's face, custom or native (LLP 1069.011.000 D1), JSON in the output
 * buffer, not a batch: {"button":bool,"title":string|null,"symbol":apple-name|null,
 * "raster","leading","fits":bool,"label":string|null,"style",...the native style}. */
uint32_t exact_press_face(ExactRuntime rt, uint32_t view);
/* A grouped list's sections and rows (LLP 1084 D4), JSON in the output
 * buffer, not a batch: {"style","sections":[{"view","header","footer","rows":
 * [{"view","custom","symbol","title","secondary","subtitle","accessory",
 * "target","pressable","destructive","disabled"}]}]}, or null. */
uint32_t exact_grouped_list(ExactRuntime rt, uint32_t view);

/* The agent API (LLP 1012): a request in the input buffer's first len bytes
 * ({"op":"tree"} / "state" / "logs" / "settle"), the reply in the output
 * buffer — JSON, not a batch. */
uint32_t exact_agent(ExactRuntime rt, size_t len);

/* The agent operations the core asks in a production build, each its own
 * export (LLP 1047.001 D11). Each answers as exact_agent answers its
 * operation, reading only the request fields named here, and returns the
 * JSON reply's length in the output buffer: the runner's outstanding work;
 * whether a quit waits ({"mustFinish":B}); the view tree ({"target"},
 * {"shallow"}); the state; one view's rows ({"id":V}, {"plan":true}); the
 * session's identity; the app's file roots; and the answer to a held
 * device request ({"op":"tap"|"type","ticket":T,"choice"|"text"}). A
 * family's own are in its header. */
uint32_t exact_outstanding(ExactRuntime rt, size_t len);
uint32_t exact_must_finish(ExactRuntime rt, size_t len);
uint32_t exact_tree(ExactRuntime rt, size_t len);
uint32_t exact_state(ExactRuntime rt, size_t len);
uint32_t exact_node(ExactRuntime rt, size_t len);
uint32_t exact_tags(ExactRuntime rt, size_t len);
uint32_t exact_app_roots(ExactRuntime rt, size_t len);
uint32_t exact_answer_ticket(ExactRuntime rt, size_t len);

/* A host line for the runner's journal (LLP 1012 §3; LLP 1035.001 D6): the
 * input buffer's first len bytes — a refused intent and its reason. Returns 0. */
uint32_t exact_log(ExactRuntime rt, size_t len);

/* What the presenter applied of the session's orientation lock (LLP 1133.029
 * §8): JSON in the input buffer's first len bytes, for the agent's
 * state.orientationlock.applied; conflict nonzero when its resolution of
 * `natural` or `current` found one. Returns 0. */
uint32_t exact_orientation_applied(ExactRuntime rt, size_t len, uint8_t conflict);

/* A command that shows system UI, about to run: {"command":"share",
 * "title","text","url","source","agent"} (LLP 1069.003) or {"command":
 * "saveFile","id","from","suggestedName","agent"} (LLP 1069.010 D3) in the
 * input buffer; the output is the runner's ruling, {"refused":…} /
 * {"ticket":N} (held for the agent) / {"present":true,…}. */
uint32_t exact_command(ExactRuntime rt, size_t len);

/* 1 when the data source's activation evaluates a TypeScript module on the
 * owner (exact_prepare_data), which the presenter then posts from the first
 * draw's own callback (LLP 1027.008 D1); 0 otherwise, and before a boot. */
uint8_t exact_evaluates_from_draw(ExactRuntime rt);

/* An auth session's word (LLP 1069.006), JSON in the input buffer:
 * {"op":"hold","ticket":N} under the agent, or {"op":"done","ticket":N,
 * "url":…} / {"op":"done","ticket":N,"status":N,"message":…}. Returns 0; the
 * executor wakes and the next pump delivers the answer. */
uint32_t exact_auth(ExactRuntime rt, size_t len);

/* How a presence check ended (LLP 1133.010 D13), JSON in the input buffer:
 * {"call":N,"status":"passed"} (the backend reads the item),
 * {"call":N,"status":"read","value":"…"}, {"call":N,"status":"read"} for an
 * item the platform dropped, or {"call":N,"status":"failed","code":…,
 * "message":…}. Returns 0; the next pump settles the call. Never journaled. */
uint32_t exact_presence(ExactRuntime rt, size_t len);

/* The keychain the presence backend keeps locked items in (D6), exported
 * when the composition links presence. Called on
 * the runtime's thread, synchronously; answered with done(reply, status,
 * bytes, len) before it returns: status 0 done, 1 not found or not capable,
 * below 0 failed with a message. op 1 add {"service","account","policy"}
 * with the value; 2 delete {"service","account"}; 3 whether the indexed
 * {"service","account"} exists, without authenticating; 4 delete every item
 * under {"service"}; 5
 * whether this build keeps locked items. Never shows the person anything. */
typedef void (*ExactPresenceReplyFn)(void *reply, int32_t status, const uint8_t *bytes, size_t len);
typedef void (*ExactPresenceKeychainFn)(uint32_t op, const uint8_t *json, size_t len, const uint8_t *value, size_t value_len, void *reply, ExactPresenceReplyFn done);
void exact_on_presence_keychain(ExactPresenceKeychainFn keychain);

/* Optional delivery composition (LLP 1030 D4). L=0 returns NULL: no store,
 * keys, selection, check or networking implementation is linked. The higher
 * update adapter supplies these calls only when the app chooses L=A. */
/* A check's result as JSON: {"line": text, "download": {seq, files, ms, entry}?}. */
typedef void (*ExactUpdateDoneFn)(void *ctx, const uint8_t *json, size_t len);
typedef struct {
    uint8_t *(*input)(size_t len);
    const uint8_t *(*output)(void);
    uint32_t (*open)(size_t len);
    uint32_t (*select)(void);
    void (*boot_succeeded)(uint64_t token);
    uint32_t (*check)(ExactUpdateDoneFn done, void *ctx);
    uint32_t (*prepare)(void);
    uint32_t (*plan)(uint64_t token);
    uint32_t (*asset)(uint64_t token, size_t len);
    uint32_t (*commit)(uint64_t token);
    void (*discard)(uint64_t token);
    uint32_t (*refuse)(uint64_t token, size_t len);
    void (*started)(uint64_t token);
} ExactDeliveryApi;
const ExactDeliveryApi *exact_delivery_api(void);
uint32_t exact_delivery_sync(ExactRuntime rt);

// Private callback for the optional watch transport; never a view or agent reply.
void exact_watch_store(const uint8_t *plan, size_t plan_len, const uint8_t *input, size_t len, void (*seal)(const uint8_t *, size_t, void (*)(const uint8_t *, size_t, size_t), size_t), void (*reply)(const uint8_t *, size_t, size_t), size_t context);

#ifdef __cplusplus
}
#endif
#endif
