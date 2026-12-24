/* Manually maintained to match crates/anofox-viz-ffi/src/lib.rs */
#ifndef ANOFOX_VIZ_FFI_H
#define ANOFOX_VIZ_FFI_H
#include <stddef.h>
#ifndef __cplusplus
#include <stdbool.h>
#endif
#ifdef __cplusplus
extern "C" {
#endif
#define ANOFOX_VIZ_OK 0
#define ANOFOX_VIZ_ERROR 1
#define ANOFOX_VIZ_NULL 2
/* Render the JSON panel spec spec[0..len] to SVG. Returns ANOFOX_VIZ_OK with
 * *out = SVG, or ANOFOX_VIZ_ERROR with *out = an error message. Always release
 * *out with anofox_viz_free (it may be NULL on allocation failure). Never
 * unwinds: Rust panics are caught and reported as ANOFOX_VIZ_ERROR. */
int anofox_viz_render(const char *spec, size_t len, char **out);
void anofox_viz_free(char *p);
/* anofox_plan_dashboard(script) and anofox_lint_dashboard(script), the calls of
 * flAPI (#1580): as anofox_viz_render, or ANOFOX_VIZ_NULL with *out = NULL when
 * the answer is SQL NULL. */
int anofox_viz_plan_dashboard(const char *script, size_t len, char **out);
int anofox_viz_lint_dashboard(const char *script, size_t len, char **out);
/* anofox_render_dashboard_svg(script, tab, view) (#1578). `query` runs one SQL
 * text in the caller's database `db`, hands its answer
 * ({"types": {"c0": "BIGINT"}, "rows": [{"c0": 1}]}) or its error message to
 * `answer`, which copies it, and returns ANOFOX_VIZ_OK or ANOFOX_VIZ_ERROR. It
 * runs on this thread and must not throw. */
typedef void (*anofox_viz_answer_fn)(void *sink, const char *text, size_t len);
typedef int (*anofox_viz_query_fn)(void *db, const char *sql, size_t len, anofox_viz_answer_fn answer, void *sink);
int anofox_viz_render_dashboard_svg(const char *script, size_t script_len, const char *tab, size_t tab_len,
                                    const char *view, size_t view_len, anofox_viz_query_fn query, void *db,
                                    char **out);
/* This build's release version (anofox_visualization_version()). Static. */
const char *anofox_viz_version(void);
/* The bundled SQL macros (single source: src/macros.rs). All returned strings
 * are static: never free them. */
size_t anofox_viz_macro_count(void);
/* field: 0 name, 1 body, 2 description, 3 example; NULL when out of range. */
const char *anofox_viz_macro_field(size_t i, int field);
/* list: 0 positional params, 1 named params (*second = default SQL),
 * 2 tags (*second = value); NULL past the end. */
const char *anofox_viz_macro_item(size_t i, int list, size_t j, const char **second);
/* The anofox integration-contract version (anofox_contract_version()). Static. */
const char *anofox_viz_contract_version(void);
/* Owner decision (#333): default DATAZOO_DISABLE_TELEMETRY to "1" for this
 * process if unset or empty/whitespace-only (an explicit non-empty value is
 * left alone), so every anofox extension loaded afterwards stays silent by
 * default. Call first thing in LoadInternal, before registering anything;
 * see anofox_visualization::host::telemetry for the thread-safety
 * reasoning. */
void anofox_viz_ensure_telemetry_default(void);
/* Is telemetry currently disabled, under the exact parsing the anofox
 * extensions use ("1"/"true"/"yes")? Call after
 * anofox_viz_ensure_telemetry_default to decide whether the best-effort
 * `SET anofox_telemetry_enabled = false` (for an anofox extension loaded
 * before this one) matches this process's intent. */
bool anofox_viz_telemetry_is_disabled(void);
#ifdef __cplusplus
}
#endif
#endif
