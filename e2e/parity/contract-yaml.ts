import { type StepParsers, boolean, count, isBoolean, isString, object, oneOf, optionalBoolean, string, strings, noPayload, withOptional } from "./contract-values";

export function utcTimestamp(stamp: string): string {
	const date = new Date(stamp);
	if (!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$/.test(stamp) ||
		!Number.isFinite(date.getTime()) || date.toISOString().replace(".000Z", "Z") !== stamp) {
		throw new Error("Expected an RFC 3339 UTC timestamp at second precision");
	}
	return stamp;
}

const LOG_LEVELS = ["ERR", "WRN", "INF", "DBG"] as const;

/** One diagnostic the YAML editor marks. Positions are 1-based `[line, column]` in UTF-16 columns; `to` is exclusive. Without `message`, the clients' texts may differ. */
export type YamlEditorDiagnostic = { from: [number, number]; to: [number, number]; severity: "error" | "warning" | "info"; source: string; message?: string };

function yamlEditorDiagnostic<Value>(value: Value): YamlEditorDiagnostic {
	const item = object(value);
	const diagnostic: YamlEditorDiagnostic = {
		from: position(item.from),
		to: position(item.to),
		severity: oneOf(["error", "warning", "info"], item.severity, "a diagnostic severity"),
		source: string(item.source),
	};
	if (item.message !== undefined) diagnostic.message = string(item.message);
	return diagnostic;
}

/** A 1-based `[line, column]` editor position. */
function position<Value>(value: Value): [number, number] {
	if (!Array.isArray(value) || value.length !== 2) throw new Error("Expected [line, column]");
	const [line, column] = value.map(count);
	if (!line || !column) throw new Error("Lines and columns start at 1");
	return [line, column];
}

export const yamlSteps = {
	toggleDetailDisclosure: (item) => {
		const label = string(item.label);
		const key = item.key === undefined ? undefined : oneOf(["Enter", "Space"] as const, item.key, "a disclosure key");
		if (key && label !== "Raw Pod status") throw new Error("Keyboard disclosure requires Raw Pod status");
		return { label, key };
	},
	expectCachedPodDetails: noPayload,
	expectRawPodStatus: (item) => {
		const open = boolean(item.open);
		return { open, contains: open ? strings(item.contains, false) : [] };
	},
	expectNoPageText: (item) => ({ text: string(item.text) }),
	clickDetailControl: (item) => ({ label: string(item.label) }),
	expectYamlDiagnostic: (item) => ({
		severity: oneOf(["error", "warning", "info"], item.severity, "a diagnostic severity"),
		source: string(item.source),
		message: string(item.message),
		path: string(item.path),
	}),
	expectNoYamlDiagnostic: (item) => ({ message: string(item.message) }),
	expectYamlApplyDescription: (item) => ({ text: string(item.text) }),
	expectNoYamlApplyDescription: noPayload,
	expectActionLoadError: (item) => ({ text: string(item.text), details: string(item.details) }),
	expectNoActionLoadError: noPayload,
	retryActionPermission: noPayload,
	expectActionLock: (item) => {
		if (!isBoolean(item.locked)) throw new Error("Expected a lock state");
		return withOptional({
			row: string(item.row), locked: item.locked,
		}, {
			reason: item.reason !== undefined ? string(item.reason) : undefined,
		});
	},
	expectYamlAbsent: (item) => ({ fragments: strings(item.fragments, false) }),
	clickActionEntry: (item) => ({ label: string(item.label), button: oneOf(["Add", "Remove", "Restore"], item.button, "an entry action") }),
	fillContainerImage: (item) => ({ container: string(item.container), value: string(item.value) }),
	openActionEditor: (item) => ({ row: oneOf(["image", "environment", "resources", "labels", "annotations", "rollback"], item.row, "an action editor") }),
	fillActionField: (item) => ({ label: string(item.label), value: string(item.value) }),
	expectYamlPicker: (item) => ({ label: string(item.label), value: string(item.value) }),
	chooseActionRevision: (item) => ({ revision: count(item.revision) }),
	["selectYamlShape"]: (item) => ({ value: string(item.value) }),
	selectYamlEncoding: (item) => ({ value: string(item.value) }),
	replaceYamlDraft: (item) => ({ value: string(item.value) }),
	expectYamlDocument: (item) => ({ value: string(item.value) }),
	formatYaml: noPayload,
	// `grows` compares the panel and editor viewport heights with the previous check's.
	expectYamlEditorFillsPanel: (item) => withOptional({}, { grows: optionalBoolean(item.grows) }),
	foldYamlLine: (item) => ({ line: count(item.line) }),
	expectYamlVisibleLines: (item) => {
		if (!Array.isArray(item.lines)) throw new Error("Expected visible line numbers");
		return { lines: item.lines.map(count) };
	},
	showYaml: noPayload,
	expectYaml: (item) => {
		if (!Array.isArray(item.contains) || !item.contains.length) throw new Error("Expected YAML fragments");
		return { contains: item.contains.map(string) };
	},
	showTab: (item) => ({ tab: string(item.tab) }),
	filterEvents: (item) => ({ filter: oneOf(["All", "Warnings", "Normal"], item.filter, "an event filter") }),
	expectDetailScroll: (item) => ({ view: oneOf(["events", "timeline"], item.view, "event or timeline view") }),
	expectEvent: (item) => ({ index: count(item.index), reason: string(item.reason), message: string(item.message) }),
	expectEventCount: (item) => ({ count: count(item.count) }),
	closeReview: noPayload,
	expectNoReview: noPayload,
	executeReview: noPayload,
	expectNoActionResult: noPayload,
	editYaml: noPayload,
	applyYaml: noPayload,
	dryRunYaml: noPayload,
	expectYamlReadOnly: noPayload,
	expectLogDownload: (item) => ({ text: string(item.text) }),
	expectLogLines: (item) => {
		// An empty list asserts that no log row renders.
		return { lines: strings(item.lines, true) };
	},
	expectLogToolbarFit: (item) => ({ state: oneOf(["Live", "Paused", "Snapshot"], item.state, "a log toolbar state") }),
	setLogTimezone: (item) => ({ zone: oneOf(["local", "utc"], item.zone, "a log timezone") }),
	fillLocalLogTime: (item) => ({ field: oneOf(["start", "end"], item.field, "a log range endpoint"), utc: utcTimestamp(string(item.utc)) }),
	filterLogs: (item) => ({ value: item.value === "" ? "" : string(item.value) }),
	editReplicas: (item) => ({ value: string(item.value) }),
	toggleLogLevel: (item) => {
		const level = LOG_LEVELS.find((candidate) => candidate === item.level);
		if (!level) throw new Error("Expected a log level");
		return { level };
	},
	expectLogsEmpty: (item) => ({ title: string(item.title) }),
	expectYamlNotice: (item) => ({ title: string(item.title) }),
	expectNoYamlNotice: (item) => ({ title: string(item.title) }),
	draftNoticeAction: (item) => ({ choice: oneOf(["Stay", "Discard"], item.choice, "a draft notice action") }),
	toggleLogRow: (item) => {
		return withOptional({
			line: string(item.line),
		}, {
			key: item.key !== undefined ? oneOf(["Enter", "Space"] as const, item.key, "a log row key") : undefined,
		});
	},
	toggleLogExpandAll: noPayload,
	expectLogRowOpen: (item) => ({ line: string(item.line), open: boolean(item.open) }),
	copyLogLine: (item) => ({ line: string(item.line), contains: string(item.contains) }),
	expectLogRangeTooltip: (item) => ({
		start: utcTimestamp(string(item.start)),
		end: utcTimestamp(string(item.end)),
	}),
	expectLogTimestampTooltip: (item) => withOptional(
		{ line: string(item.line), value: item.local === true ? utcTimestamp(string(item.value)) : string(item.value) },
		{ local: optionalBoolean(item.local) },
	),
	expectRestorePrompt: (item) => {
		return withOptional({
			visible: boolean(item.visible),
		}, {
			count: item.count !== undefined ? count(item.count) : undefined,
		});
	},
	restorePromptControl: (item) => ({ control: oneOf(["Start saved", "Review", "Skip", "Auto-start"], item.control, "a restore prompt control") }),
	expectRevisionStatus: (item) => ({ text: string(item.text), forbidden: boolean(item.forbidden) }),
	selectRevision: (item) => withOptional({ label: string(item.label) }, { belowFold: optionalBoolean(item.belowFold) }),
	reviewAction: (item) => ({ label: string(item.label) }),
	expectRevisionDiff: (item) => ({ selected: string(item.selected), comparison: string(item.comparison), contains: strings(item.contains, false) }),
	expectReview: (item) => ({ title: string(item.title), description: string(item.description), contains: strings(item.contains, false) }),
	showReviewDiff: (item) => {
		return item.key === undefined ? {} : { key: oneOf(["Enter", "Space"] as const, item.key, "a disclosure key") };
	},
	expectDeleteReview: (item) => {
		if (!isString(item.controller)) throw new Error("Expected a controller, empty when the target has none");
		return { name: string(item.name), context: string(item.context), namespace: string(item.namespace), controller: item.controller, consequence: string(item.consequence) };
	},
	expectActionResult: (item) => ({ text: string(item.text) }),
	expectDryRun: (item) => ({ contains: strings(item.contains, false) }),
	expectYamlEditorDiagnostics: (item) => {
		if (!Array.isArray(item.diagnostics)) throw new Error("Expected a list of editor diagnostics");
		return { diagnostics: item.diagnostics.map(yamlEditorDiagnostic) };
	},
} satisfies StepParsers;
