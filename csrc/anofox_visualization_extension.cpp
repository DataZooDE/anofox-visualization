#include "anofox_visualization_extension.hpp"
#include "anofox_viz_ffi.h"
#include "anofox_visualization_banner.hpp"
#include "duckdb.hpp"
#include "duckdb/main/extension/extension_loader.hpp"
#include "duckdb/catalog/default/default_functions.hpp"
#include "duckdb/parser/parsed_data/create_scalar_function_info.hpp"
#include "duckdb/parser/parsed_data/create_macro_info.hpp"
#include "duckdb/parser/parser.hpp"
#include "duckdb/parser/expression/columnref_expression.hpp"
#include "duckdb/function/scalar_macro_function.hpp"
// #352: DuckDB 2.0 keys CreateInfo's qualified name and
// MacroFunction::default_parameters on `Identifier`, not `string`. This
// header exists on both v1.5.6 (where it provides a backport shim with
// implicit string<->Identifier conversions) and v2.0.0 (where those
// conversions are explicit) -- see the comments on AnofoxMacroInfo() below.
#include "duckdb/common/identifier.hpp"
#include <chrono>
#include <cmath>
#include <condition_variable>
#include <mutex>
#include <string>
#include <thread>
#ifdef _WIN32
#include <cctype>
#include <cstdlib>
#endif

// The build stamps EXT_VERSION_ANOFOX_VISUALIZATION from the git tag; the
// fallback keeps the banner honest in local builds that do not, and matches
// what AnofoxVisualizationExtension::Version() reports below.
// ANOFOX_VIZ_CARGO_VERSION is injected by CMakeLists.txt from the workspace
// Cargo.toml — the single version source of truth.
#ifndef ANOFOX_VIZ_CARGO_VERSION
#define ANOFOX_VIZ_CARGO_VERSION "unknown"
#endif
#ifdef EXT_VERSION_ANOFOX_VISUALIZATION
#define ANOFOX_VISUALIZATION_BANNER_VERSION EXT_VERSION_ANOFOX_VISUALIZATION
#else
#define ANOFOX_VISUALIZATION_BANNER_VERSION ANOFOX_VIZ_CARGO_VERSION
#endif

// Deliberately outside namespace duckdb: the banner library is DuckDB-agnostic
// and the guard macro refers to this object from every guarded source file.
const datazoo::BannerInfo ANOFOX_VISUALIZATION_BANNER {
    "anofox_visualization", ANOFOX_VISUALIZATION_BANNER_VERSION,
    "https://github.com/DataZooDE/anofox-visualization"};

namespace duckdb {

// anofox_render(spec VARCHAR) -> VARCHAR (SVG). Delegates to the Rust FFI.
// NULL in -> NULL out (UnaryExecutor skips invalid rows). A bad spec, an
// oversize spec (rows / width / height caps) or an internal renderer failure is
// a real SQL error, not an error string disguised as a result.
static void AnofoxRenderFunction(DataChunk &args, ExpressionState &state, Vector &result) {
	UnaryExecutor::Execute<string_t, string_t>(args.data[0], result, args.size(), [&](string_t spec) {
		char *out = nullptr;
		int rc = anofox_viz_render(spec.GetData(), spec.GetSize(), &out);
		std::string text = out ? std::string(out) : std::string("anofox_render: out of memory");
		if (out) {
			anofox_viz_free(out);
		}
		if (rc != ANOFOX_VIZ_OK) {
			throw InvalidInputException(text);
		}
		return StringVector::AddString(result, text);
	});
}

// anofox_plan_dashboard(script) and anofox_lint_dashboard(script), which flAPI
// calls at startup (#1580). NULL in -> NULL out; a script that can't be planned
// is a SQL error. Value by value: a call has one row, and DuckDB 2.0 dropped the
// executor of 1.5.6 that can return NULL.
template <int (*CALL)(const char *, size_t, char **)>
static void DashboardTextFunction(DataChunk &args, ExpressionState &state, Vector &result) {
	const bool constant = args.AllConstant();
	result.SetVectorType(constant ? VectorType::CONSTANT_VECTOR : VectorType::FLAT_VECTOR);
	const idx_t count = constant ? 1 : args.size();
	for (idx_t i = 0; i < count; i++) {
		auto script = args.data[0].GetValue(i);
		if (script.IsNull()) {
			result.SetValue(i, Value(LogicalType::VARCHAR));
			continue;
		}
		auto &text = StringValue::Get(script);
		char *out = nullptr;
		const int rc = CALL(text.data(), text.size(), &out);
		const std::string answer = out ? std::string(out) : std::string();
		anofox_viz_free(out);
		if (rc == ANOFOX_VIZ_ERROR) {
			throw InvalidInputException(answer.empty() ? std::string("out of memory") : answer);
		}
		result.SetValue(i, rc == ANOFOX_VIZ_NULL ? Value(LogicalType::VARCHAR) : Value(answer));
	}
}

// The bundled SQL macros (anofox_bar/_line/_xy/…, anofox_plot_*): the table
// lives in the Rust core (src/macros.rs) and is read through the FFI, so the
// C-API build (duckext/, CREATE MACRO) and this build share byte-identical
// bodies.
//
// Registered as internal catalog entries rather than by executing "CREATE OR
// REPLACE MACRO ..." against a connection. Two reasons:
//
//   1. A macro created by running SQL cannot carry documentation. CREATE MACRO has no
//      syntax for a description, and COMMENT ON MACRO populates
//      duckdb_functions().comment, which is a different column from .description --
//      so they were invisible to any agent reading the catalog. CreateMacroInfo
//      derives from CreateFunctionInfo, so this path can carry the metadata (and tags).
//   2. Executing CREATE MACRO wrote them into whatever database the user happened to
//      have open, persisting extension-owned definitions into their file. Registering
//      them as internal catalog entries is what DuckDB's own json extension does.
//
// #352: DuckDB 2.0 made `Parser::ParseExpressionList` an instance method (it
// was `static` through 1.5.6), reached via `Parser::GetBuiltinParser()` --
// built-in grammar, no ClientContext/session state, matching what the
// static method gave us since this only ever parses macro bodies baked into
// the extension, never a caller's SQL. The extension-ci-tools build for
// either DuckDB version does not reliably expose a `DUCKDB_MAJOR_VERSION`
// preprocessor define to this translation unit, so the two call shapes
// (static class method vs. instance method) are picked by overload
// resolution on what the compiled headers declare: the `int` overload exists
// only where `Parser::GetBuiltinParser()` does. Not on a header's presence:
// `__has_include("duckdb/parser/token_iterator.hpp")` also finds a system
// DuckDB 2.0's copy (/usr/include/duckdb) from a 1.5.6 build. The template
// parameter keeps the lookup dependent, so SFINAE can discard the overload.
template <class P>
static auto ParseExpressionListWith(const std::string &sql, int)
    -> decltype(P::GetBuiltinParser().ParseExpressionList(sql)) {
	auto parser = P::GetBuiltinParser();
	return parser.ParseExpressionList(sql);
}
template <class P>
static vector<unique_ptr<ParsedExpression>> ParseExpressionListWith(const std::string &sql, long) {
	return P::ParseExpressionList(sql);
}
static vector<unique_ptr<ParsedExpression>> AnofoxParseExpressionList(const std::string &sql) {
	return ParseExpressionListWith<Parser>(sql, 0);
}

template <class P, class = void>
struct HasBuiltinParser : std::false_type {};
template <class P>
struct HasBuiltinParser<P, decltype(void(P::GetBuiltinParser()))> : std::true_type {};
template <class F, class = void>
struct HasSignature : std::false_type {};
template <class F>
struct HasSignature<F, decltype(void(std::declval<F &>().GetSignature()))> : std::true_type {};

// DuckDB 2.0 (the line with a FunctionSignature): parameters carry their own
// names, and duckdb_functions() prefers those over the description's
// parameter_names, so an unnamed one would show up as `col0` (#372). A
// LogicalType-only argument is POSITIONAL_ONLY there, and SetName keeps the
// kind, so the parameter is replaced by a STANDARD one: `spec := ...` binds.
// 1.5.6 has no signature on the function; the false_type overload is a no-op.
template <class F>
static void NameParameter(F &function, idx_t index, const char *name, std::true_type) {
	auto &param = function.GetSignature().GetParameter(index);
	using Param = typename std::decay<decltype(param)>::type;
	param = Param(Identifier(name), param.GetType());
}
template <class F>
static void NameParameter(F &, idx_t, const char *, std::false_type) {
}
// On DuckDB 2.0 the no-op fallback must never be chosen: the parameter would
// silently lose its name with the build still green.
static_assert(!HasBuiltinParser<Parser>::value || HasSignature<ScalarFunction>::value,
              "DuckDB 2.0 API without FunctionSignature: update NameParameter");

// Built like DefaultFunctionGenerator::CreateInternalMacroInfo, without its
// fixed-size parameter arrays.
static unique_ptr<CreateMacroInfo> AnofoxMacroInfo(idx_t i) {
	auto field = [&](int f) {
		const char *p = anofox_viz_macro_field(i, f);
		return std::string(p ? p : "");
	};
	auto expressions = AnofoxParseExpressionList(field(1));
	if (expressions.size() != 1) {
		throw InternalException("anofox_visualization: macro %s must be one expression", field(0));
	}
	auto function = make_uniq<ScalarMacroFunction>(std::move(expressions[0]));
	const char *second = nullptr;
	for (size_t j = 0; const char *p = anofox_viz_macro_item(i, 0, j, &second); j++) {
		function->parameters.push_back(make_uniq<ColumnRefExpression>(p));
	}
	for (size_t j = 0; const char *p = anofox_viz_macro_item(i, 1, j, &second); j++) {
		auto defaults = AnofoxParseExpressionList(second ? second : "NULL");
		if (defaults.size() != 1) {
			throw InternalException("anofox_visualization: bad default for %s", std::string(p));
		}
		function->parameters.push_back(make_uniq<ColumnRefExpression>(p));
		// #352: an explicit Identifier(p) key, not a bare std::string: on 2.0
		// default_parameters is keyed on Identifier (whose string constructor
		// is explicit there), and on 1.5.6 Identifier's backport shim converts
		// back to string implicitly either way -- so this spelling, the one
		// the 2.0 branch itself writes, compiles unchanged on both (see the
		// identifier.hpp include above).
		function->default_parameters.insert(make_pair(Identifier(p), std::move(defaults[0])));
	}
	auto info = make_uniq<CreateMacroInfo>(CatalogType::MACRO_ENTRY);
	info->macros.push_back(std::move(function));
	// #352: same reasoning -- SetSchema/SetName(Identifier(...)) is the 2.0
	// spelling; 1.5.6's backport shims (SetSchema(string), SetName(string),
	// plus Identifier's implicit conversion back to string) make it compile
	// to the same assignment there too. No #if needed.
	info->SetSchema(DEFAULT_SCHEMA);
	info->SetName(Identifier(field(0)));
	info->temporary = true;
	info->internal = true;
	for (size_t j = 0; const char *k = anofox_viz_macro_item(i, 2, j, &second); j++) {
		info->tags[k] = second ? second : "";
	}
	FunctionDescription desc;
	desc.description = field(2);
	desc.examples = {field(3)};
	desc.categories = {"visualization"};
	// parameter_names is deliberately unset: a macro already reports its real
	// parameter names, and a non-empty parameter_names would replace the whole list.
	info->descriptions.push_back(std::move(desc));
	return info;
}

// Owner decision (#333): default DATAZOO_DISABLE_TELEMETRY to "1" for this
// process — before registering anything — so every anofox extension this
// DuckDB loads afterwards (including a LOAD that follows ours in the same
// session) stays silent by default; an explicit non-empty value is left
// alone, an unset or empty/whitespace-only one is not (see anofox_viz_ffi.h
// / anofox_visualization::host::telemetry for the parsing and the
// thread-safety reasoning). Then, best effort, for an anofox extension
// loaded BEFORE us in this database: its load event may already have been
// reported, but `anofox_telemetry_enabled` -- a setting shared by name
// across every anofox extension -- can still be turned off for the rest of
// this session, if it exists (duckdb_settings() is checked first so this is
// a silent no-op otherwise). It only reaches whichever anofox extension
// registered the setting first, so load order still matters: load
// anofox_visualization first, or set the environment variable before
// anything loads, when that matters (docs/DOCS.md).
#ifdef _WIN32
// Windows only (#333/#335): this extension is one Rust-staticlib-into-C++
// link unit (Corrosion builds `anofox_viz_ffi` for this CMake project, which
// targets the static CRT via the `x64-windows-static-release` vcpkg
// triplet) -- but whether Corrosion also matches the Rust target's
// `crt-static` feature to that choice, so `anofox_viz_ensure_telemetry_
// default()`'s own `_wputenv_s` call ends up writing through the SAME CRT
// this C++ code uses, is NOT verified (`CMakeLists.txt`'s
// `corrosion_import_crate` call sets no such option; it may not match). This
// defensive, independent write from the C++ side does not depend on that
// matching holding either way: this module's own `getenv()` (and any future
// C++ code of ours that might call it, such as a telemetry library linked
// directly into THIS extension rather than reached through the Rust FFI)
// sees "1" unconditionally, from a second, C++-native path. Same semantics
// as the Rust side (anofox_visualization::host::telemetry, see its
// `windows_crt` module docs for the full CRT analysis): unset or
// empty/whitespace-only gets the default; any other explicit value,
// whatever it is, is left alone.
static void EnsureTelemetryDefaultWinCrt() {
	const char *cur = std::getenv("DATAZOO_DISABLE_TELEMETRY");
	bool explicit_value = false;
	if (cur) {
		for (const char *p = cur; *p; p++) {
			if (!std::isspace(static_cast<unsigned char>(*p))) {
				explicit_value = true;
				break;
			}
		}
	}
	if (!explicit_value) {
		_putenv_s("DATAZOO_DISABLE_TELEMETRY", "1");
	}
}
#endif

static void EnsureTelemetryDefault(ExtensionLoader &loader) {
#ifdef _WIN32
	EnsureTelemetryDefaultWinCrt();
#endif
	anofox_viz_ensure_telemetry_default();
	if (!anofox_viz_telemetry_is_disabled()) {
		return; // an explicit opt-in must not be overridden by a forced SET
	}
	Connection conn(loader.GetDatabaseInstance());
	auto has_setting =
	    conn.Query("SELECT 1 FROM duckdb_settings() WHERE name = 'anofox_telemetry_enabled'");
	if (has_setting && !has_setting->HasError() && has_setting->RowCount() > 0) {
		conn.Query("SET anofox_telemetry_enabled = false");
	}
}

// A name of DuckDB 1.5.6 (a string) or 2.0 (an Identifier).
static inline const string &NameText(const string &name) {
	return name;
}
template <class T>
static auto NameText(const T &name) -> decltype(name.GetIdentifierName()) {
	return name.GetIdentifierName();
}

// A value as JSON text, as DuckDB's to_json writes it. Written out here: the
// json extension may not be loaded.
static void AppendJson(const Value &v, std::string &out);

static void AppendJsonString(const std::string &s, std::string &out) {
	out += '"';
	for (const unsigned char c : s) {
		if (c == '"' || c == '\\') {
			out += '\\';
			out += static_cast<char>(c);
		} else if (c < 0x20) {
			char buf[8];
			snprintf(buf, sizeof(buf), "\\u%04x", c);
			out += buf;
		} else {
			out += static_cast<char>(c);
		}
	}
	out += '"';
}

static void AppendJsonList(const vector<Value> &items, std::string &out) {
	out += '[';
	for (idx_t i = 0; i < items.size(); i++) {
		out += i ? "," : "";
		AppendJson(items[i], out);
	}
	out += ']';
}

static void AppendJson(const Value &v, std::string &out) {
	if (v.IsNull()) {
		out += "null";
		return;
	}
	const auto &type = v.type();
	switch (type.id()) {
	case LogicalTypeId::BOOLEAN:
		out += BooleanValue::Get(v) ? "true" : "false";
		return;
	case LogicalTypeId::FLOAT:
	case LogicalTypeId::DOUBLE: {
		const double d = v.GetValue<double>();
		out += std::isfinite(d) ? v.ToString() : "null";
		return;
	}
	case LogicalTypeId::LIST:
		AppendJsonList(ListValue::GetChildren(v), out);
		return;
	case LogicalTypeId::ARRAY:
		AppendJsonList(ArrayValue::GetChildren(v), out);
		return;
	case LogicalTypeId::STRUCT: {
		auto &children = StructValue::GetChildren(v);
		out += '{';
		for (idx_t i = 0; i < children.size(); i++) {
			out += i ? "," : "";
			AppendJsonString(NameText(StructType::GetChildName(type, i)), out);
			out += ':';
			AppendJson(children[i], out);
		}
		out += '}';
		return;
	}
	case LogicalTypeId::MAP: {
		out += '{';
		bool first = true;
		for (auto &entry : MapValue::GetChildren(v)) {
			auto &pair = StructValue::GetChildren(entry);
			out += first ? "" : ",";
			first = false;
			AppendJsonString(pair[0].ToString(), out);
			out += ':';
			AppendJson(pair[1], out);
		}
		out += '}';
		return;
	}
	default:
		if (type.IsNumeric()) {
			out += v.ToString();
		} else {
			AppendJsonString(v.ToString(), out);
		}
	}
}

// The database of one anofox_render_dashboard_svg call: a connection of its
// own. The caller's is in the middle of a query, and what a dashboard's setup
// creates must not meet another call's. DuckDB tells the caller of an interrupt
// (flAPI's timeout) but not this connection, so a thread passes it on.
class DashboardDatabase {
public:
	// A picture of more rows than this shows nothing more.
	static constexpr idx_t MAX_ROWS = 100000;

	explicit DashboardDatabase(ClientContext &caller) : caller(caller), con(*caller.db) {
		// what an unqualified name and a timestamp mean, as in the caller
		for (const char *name : {"search_path", "TimeZone"}) {
			Value value;
			if (caller.TryGetCurrentSetting(name, value) && !value.IsNull() && !value.ToString().empty()) {
				con.Query("SET " + std::string(name) + " = " + value.ToSQLString());
			}
		}
		watch = std::thread([this] {
			std::unique_lock<std::mutex> lock(done_lock);
			while (!wake.wait_for(lock, std::chrono::milliseconds(20), [this] { return done; })) {
				if (this->caller.IsInterrupted()) {
					con.Interrupt();
				}
			}
		});
	}
	DashboardDatabase(const DashboardDatabase &) = delete;
	DashboardDatabase &operator=(const DashboardDatabase &) = delete;
	~DashboardDatabase() {
		{
			std::lock_guard<std::mutex> lock(done_lock);
			done = true;
		}
		wake.notify_all();
		watch.join();
	}

	static int Query(void *db, const char *sql, size_t len, anofox_viz_answer_fn answer, void *sink) {
		std::string text;
		int rc = ANOFOX_VIZ_OK;
		try {
			static_cast<DashboardDatabase *>(db)->Run(std::string(sql, len), text);
		} catch (std::exception &e) {
			text = ErrorData(e).RawMessage();
			rc = ANOFOX_VIZ_ERROR;
		} catch (...) {
			text = "unknown error";
			rc = ANOFOX_VIZ_ERROR;
		}
		answer(sink, text.data(), text.size());
		return rc;
	}

private:
	void Run(const std::string &sql, std::string &out) {
		if (caller.IsInterrupted()) {
			throw InterruptException();
		}
		auto result = con.Query(sql);
		if (result->HasError()) {
			result->ThrowError();
		}
		vector<std::string> names;
		for (idx_t c = 0; c < result->ColumnCount(); c++) {
			std::string name;
			AppendJsonString(NameText(result->ColumnName(c)), name);
			names.push_back(name + ":");
		}
		out = "{\"types\":{";
		std::string rows_json;
		idx_t rows = 0;
		while (true) {
			auto chunk = result->Fetch();
			if (result->HasError()) {
				result->ThrowError();
			}
			if (!chunk || chunk->size() == 0) {
				break;
			}
			if (rows + chunk->size() > MAX_ROWS) {
				throw InvalidInputException("a panel has more than %llu rows", MAX_ROWS);
			}
			for (idx_t c = 0; rows == 0 && c < names.size(); c++) {
				out += (c ? "," : "") + names[c];
				AppendJsonString(chunk->data[c].GetType().ToString(), out);
			}
			for (idx_t r = 0; r < chunk->size(); r++, rows++) {
				rows_json += rows ? ",{" : "{";
				for (idx_t c = 0; c < names.size(); c++) {
					rows_json += (c ? "," : "") + names[c];
					AppendJson(chunk->GetValue(c, r), rows_json);
				}
				rows_json += '}';
			}
		}
		out += "},\"rows\":[" + rows_json + "]}";
	}

	ClientContext &caller;
	Connection con;
	// not `mutex`: MSVC takes that for duckdb::mutex inside the lambda
	std::mutex done_lock;
	std::condition_variable wake;
	bool done = false;
	std::thread watch;
};

// anofox_render_dashboard_svg(script, tab, view), flAPI's fallback where the
// host blocks WebAssembly (#1578).
static void DashboardSvgFunction(DataChunk &args, ExpressionState &state, Vector &result) {
	auto &context = state.GetContext();
	result.SetVectorType(VectorType::FLAT_VECTOR);
	for (idx_t i = 0; i < args.size(); i++) {
		const Value values[3] = {args.data[0].GetValue(i), args.data[1].GetValue(i), args.data[2].GetValue(i)};
		if (values[0].IsNull() || values[1].IsNull() || values[2].IsNull()) {
			result.SetValue(i, Value(LogicalType::VARCHAR));
			continue;
		}
		auto &script = StringValue::Get(values[0]);
		auto &tab = StringValue::Get(values[1]);
		auto &view = StringValue::Get(values[2]);
		char *out = nullptr;
		int rc;
		{
			DashboardDatabase db(context);
			rc = anofox_viz_render_dashboard_svg(script.data(), script.size(), tab.data(), tab.size(), view.data(),
			                                     view.size(), DashboardDatabase::Query, &db, &out);
		}
		const std::string answer = out ? std::string(out) : std::string();
		anofox_viz_free(out);
		if (context.IsInterrupted()) {
			throw InterruptException();
		}
		if (rc != ANOFOX_VIZ_OK) {
			throw InvalidInputException(answer.empty() ? std::string("out of memory") : answer);
		}
		result.SetValue(i, Value(answer));
	}
}

static void RegisterDashboardFunctions(ExtensionLoader &loader) {
	auto add = [&](const char *name, scalar_function_t function, const char *description, const char *example) {
		ScalarFunction f(name, {LogicalType::VARCHAR}, LogicalType::VARCHAR, std::move(function));
		NameParameter(f, 0, "script", HasSignature<ScalarFunction> {});
		f.SetErrorMode(FunctionErrors::CAN_THROW_RUNTIME_ERROR);
		CreateScalarFunctionInfo info(std::move(f));
		FunctionDescription desc;
		desc.description = description;
		desc.parameter_names = {"script"};
		desc.parameter_types = {LogicalType::VARCHAR};
		desc.examples = {example};
		desc.categories = {"visualization"};
		info.descriptions.push_back(std::move(desc));
		loader.RegisterFunction(std::move(info));
	};
	add("anofox_plan_dashboard",
	    DATAZOO_GUARD(ANOFOX_VISUALIZATION_BANNER, DashboardTextFunction<anofox_viz_plan_dashboard>),
	    "The plan of a dashboard script for flAPI (contract version 1), as JSON: setup, variables, tabs and one "
	    "query per panel. Fails when flAPI can't serve the script: anofox_lint_dashboard says why.",
	    "anofox_plan_dashboard('SELECT 42::METRIC, ''Answer''::LABEL;')");
	add("anofox_lint_dashboard",
	    DATAZOO_GUARD(ANOFOX_VISUALIZATION_BANNER, DashboardTextFunction<anofox_viz_lint_dashboard>),
	    "What keeps flAPI from serving a dashboard script (severity 'error') and what is worth a look ('warning'), "
	    "as a JSON array of {severity, panel, message, code}; NULL when there is nothing.",
	    "anofox_lint_dashboard('SELECT 42::METRIC, ''Answer''::LABEL;')");

	{
		ScalarFunction f("anofox_render_dashboard_svg", {LogicalType::VARCHAR, LogicalType::VARCHAR, LogicalType::VARCHAR},
		                 LogicalType::VARCHAR, DATAZOO_GUARD(ANOFOX_VISUALIZATION_BANNER, DashboardSvgFunction));
		NameParameter(f, 0, "script", HasSignature<ScalarFunction> {});
		NameParameter(f, 1, "tab", HasSignature<ScalarFunction> {});
		NameParameter(f, 2, "view", HasSignature<ScalarFunction> {});
		f.SetErrorMode(FunctionErrors::CAN_THROW_RUNTIME_ERROR);
		// it reads tables: never folded, never reused
		f.SetVolatile();
		CreateScalarFunctionInfo info(std::move(f));
		FunctionDescription desc;
		desc.description = "One tab of a dashboard as an SVG, without its tables: flAPI's fallback where the host blocks "
		                   "WebAssembly. Runs the dashboard on a connection of its own. The view is JSON with the "
		                   "variables' values and the columns to hide, which must be given.";
		desc.parameter_names = {"script", "tab", "view"};
		desc.parameter_types = {LogicalType::VARCHAR, LogicalType::VARCHAR, LogicalType::VARCHAR};
		desc.examples = {"anofox_render_dashboard_svg('SELECT 42::METRIC, ''Answer''::LABEL;', 'main', "
		                 "'{\"vars\": {}, \"redact\": []}')"};
		desc.categories = {"visualization"};
		info.descriptions.push_back(std::move(desc));
		loader.RegisterFunction(std::move(info));
	}

	ScalarFunction version("anofox_visualization_version", {}, LogicalType::VARCHAR,
	                       [](DataChunk &args, ExpressionState &state, Vector &result) {
		                       result.SetVectorType(VectorType::CONSTANT_VECTOR);
		                       ConstantVector::GetData<string_t>(result)[0] =
		                           StringVector::AddString(result, anofox_viz_version());
	                       });
	CreateScalarFunctionInfo info(std::move(version));
	FunctionDescription desc;
	desc.description = "The version of this extension. The renderer bundle that flAPI serves must have the same.";
	desc.examples = {"anofox_visualization_version()"};
	desc.categories = {"metadata"};
	info.descriptions.push_back(std::move(desc));
	loader.RegisterFunction(std::move(info));
}

void LoadInternal(ExtensionLoader &loader) {
	EnsureTelemetryDefault(loader);
	// Guarded: anofox_render is the single user-facing entry point. Every
	// anofox_bar/_line/_scatter/_area/_xy/_xyc macro below expands to a call to
	// it, so one guard puts the issue link on a failure from any of them.
	ScalarFunction render("anofox_render", {LogicalType::VARCHAR}, LogicalType::VARCHAR,
	                      DATAZOO_GUARD(ANOFOX_VISUALIZATION_BANNER, AnofoxRenderFunction));
	NameParameter(render, 0, "spec", HasSignature<ScalarFunction> {});
	// A bad spec is a real SQL error (InvalidInputException). DuckDB 2.0
	// turns an error from a function not marked fallible into an INTERNAL
	// error (#372); SetErrorMode exists on 1.5.6 and 2.0 alike.
	render.SetErrorMode(FunctionErrors::CAN_THROW_RUNTIME_ERROR);
	{
		CreateScalarFunctionInfo info(std::move(render));
		FunctionDescription desc;
		desc.description =
		    "Render a chart specification to an SVG string. The spec is JSON carrying 'rows' (the data), "
		    "'roles' (which column plays which part: XAXIS, BARCHART, CATEGORY, ...) and optional 'width' "
		    "and 'height' -- or 'plot' (terms, prediction, curve, summary, obs, diagnostics, tests, compare, "
		    "partial, auto) with rows "
		    "named by the anofox contract. The anofox_bar/_xy/... and anofox_plot_* macros build this spec for you.";
		desc.parameter_names = {"spec"};
		desc.parameter_types = {LogicalType::VARCHAR};
		desc.examples = {"anofox_render(json_object('rows', to_json([{c0: 'Jan', c1: 10}]), "
		                 "'roles', '[[0,\"XAXIS\"],[1,\"BARCHART\"]]'::JSON))"};
		desc.categories = {"visualization"};
		info.descriptions.push_back(std::move(desc));
		loader.RegisterFunction(std::move(info));
	}

	// anofox_contract_version() is shared by the anofox family (statistics,
	// forecast, visualization): whichever extension loads first registers it.
	// The version itself lives in the Rust core (src/contract.rs).
	if (!loader.TryGetFunction("anofox_contract_version")) {
		ScalarFunction version("anofox_contract_version", {}, LogicalType::VARCHAR,
		                       [](DataChunk &args, ExpressionState &state, Vector &result) {
			                       result.SetVectorType(VectorType::CONSTANT_VECTOR);
			                       ConstantVector::GetData<string_t>(result)[0] =
			                           StringVector::AddString(result, anofox_viz_contract_version());
		                       });
		CreateScalarFunctionInfo info(std::move(version));
		FunctionDescription desc;
		desc.description = "Returns the version of the anofox integration contract (output schemas and "
		                   "duckdb_functions() tags) whose tables the anofox_plot_* macros consume.";
		desc.examples = {"anofox_contract_version()"};
		desc.categories = {"metadata"};
		info.descriptions.push_back(std::move(desc));
		loader.RegisterFunction(std::move(info));
	}

	RegisterDashboardFunctions(loader);

	for (idx_t i = 0; i < anofox_viz_macro_count(); i++) {
		auto info = AnofoxMacroInfo(i);
		loader.RegisterFunction(*info);
	}

	datazoo::RegisterBannerOption(loader);
	// Last, so a load that fails earlier never advertises itself. Silent unless
	// stderr is a terminal and the ~/.duckdb stamp is over a day old.
	datazoo::ShowBanner(ANOFOX_VISUALIZATION_BANNER);
}

void AnofoxVisualizationExtension::Load(ExtensionLoader &loader) {
	LoadInternal(loader);
}
std::string AnofoxVisualizationExtension::Name() {
	return "anofox_visualization";
}
std::string AnofoxVisualizationExtension::Version() const {
#ifdef EXT_VERSION_ANOFOX_VISUALIZATION
	return EXT_VERSION_ANOFOX_VISUALIZATION;
#else
	return ANOFOX_VIZ_CARGO_VERSION;
#endif
}

} // namespace duckdb

extern "C" {
DUCKDB_CPP_EXTENSION_ENTRY(anofox_visualization, loader) {
	duckdb::LoadInternal(loader);
}
DUCKDB_EXTENSION_API const char *anofox_visualization_version() {
	return duckdb::DuckDB::LibraryVersion();
}
}
