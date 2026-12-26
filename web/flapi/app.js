// The entry of the renderer bundle that flAPI serves (#1579): a classic script,
// so it only loads page.mjs. scripts/release/build-flapi.sh puts the bundle
// together.
import(new URL("page.mjs", document.currentScript.src)).then((m) => m.start(window.__flapiDashboardApp));
