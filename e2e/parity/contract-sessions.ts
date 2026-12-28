import { LIVE_SCRIPTS } from "../../src/lib/tauri-dev-mock-live";
import { type StepParsers, boolean, count, object, oneOf, optionalBoolean, plainString, string, strings, noPayload, withOptional } from "./contract-values";

export const sessionsSteps = {
	pickFormOption: (item) => ({ label: string(item.label), option: string(item.option) }),
	expectFormValue: (item) => ({ label: string(item.label), value: plainString(item.value) }),
	mockTiming: (item) => {
		const control = object(item.control);
		const timing: import("../../src/lib/tauri-dev-mock-timing").TimingControl = {
			operation: oneOf(["hold", "dirty", "contend", "release", "fail", "failOnce", "expectRequests", "expectPending", "expectNoRetry", "expectNoError"], control.operation, "a timing operation"),
			command: string(control.command), context: control.context === "" ? "" : string(control.context),
		};
		if (control.kind !== undefined) timing.kind = string(control.kind);
		if (control.namespace !== undefined) timing.namespace = string(control.namespace);
		if (control.count !== undefined) timing.count = count(control.count);
		if (control.credentialPlugin !== undefined) timing.credentialPlugin = boolean(control.credentialPlugin);
		if (control.credentialCommand !== undefined) timing.credentialCommand = boolean(control.credentialCommand);
		return { control: timing };
	},
	expectLiveSessionCount: (item) => ({ count: count(item.count) }),
	expectPortForward: (item) => ({ title: string(item.title) }),
	openLiveSessionPopover: noPayload,
	expectLiveSessionRow: (item) => {
		return withOptional({
			target: string(item.target), status: string(item.status), controls: strings(item.controls, false),
		}, {
			url: item.url !== undefined ? string(item.url) : undefined,
			local: item.local !== undefined ? string(item.local) : undefined,
		});
	},
	liveSessionControl: (item) => {
		return withOptional({
			operation: oneOf(["Show", "Reconnect", "Copy", "Stop", "Manage"], item.operation, "a live-session control"),
		}, {
			target: item.target !== undefined ? string(item.target) : undefined,
			local: item.local !== undefined ? string(item.local) : undefined,
		});
	},
	expectHealthTooltip: (item) => ({ kind: string(item.kind), namespace: string(item.namespace), name: string(item.name), state: string(item.state), source: string(item.source), statuses: strings(item.statuses, true), partial: boolean(item.partial) }),
	expectTimestampTooltip: (item) => ({ kind: string(item.kind), namespace: string(item.namespace), name: string(item.name), value: string(item.value) }),
	expectEventTimeTooltip: (item) => ({ index: count(item.index) }),
	terminalFit: (item) => ({ width: count(item.width), height: count(item.height) }),
	terminalOutput: (item) => ({ data: string(item.data), container: string(item.container) }),
	terminalSelect: (item) => ({ row: count(item.row), col: count(item.col), endRow: count(item.endRow), endCol: count(item.endCol), word: optionalBoolean(item.word) ?? false, line: optionalBoolean(item.line) ?? false, alt: optionalBoolean(item.alt) ?? false }),
	terminalCopy: (item) => ({ text: item.text === "" ? "" : string(item.text) }),
	terminalPaste: (item) => ({ text: item.text === "" ? "" : string(item.text) }),
	terminalPrimaryPaste: (item) => ({ text: string(item.text) }),
	terminalScroll: (item) => ({ rows: count(item.rows) }),
	terminalDragOutside: (item) => ({ row: count(item.row), col: count(item.col), edge: oneOf(["above", "below"], item.edge, "a terminal edge") }),
	terminalRelease: (item) => ({ ms: count(item.ms) }),
	terminalFocus: (item) => {
		const focused = boolean(item.focused);
		if (item.key === undefined) return { focused };
		if (!focused) throw new Error("Only focusing the terminal takes a key");
		return { focused, key: oneOf(["Tab"], item.key, "a terminal focus key") };
	},
	terminalKey: (item) => ({ key: oneOf(["Tab"] as const, item.key, "a terminal key") }),
	terminalRightClick: (item) => ({ row: count(item.row), col: count(item.col) }),
	expectTerminalCursor: (item) => {
		return withOptional({
			cursor: oneOf(["block", "block blink", "bar", "bar blink", "underline", "underline blink", "outline"], item.cursor, "a cursor paint"),
		}, {
			row: item.row !== undefined && item.row !== null ? count(item.row) : undefined,
			col: item.col !== undefined && item.col !== null ? count(item.col) : undefined,
		});
	},
	expectSavedStart: (item) => ({ enabled: boolean(item.enabled), hint: item.hint === undefined ? undefined : string(item.hint) }),
	configurePreset: (item) => ({ label: string(item.label), context: string(item.context), namespace: string(item.namespace), service: string(item.service), remote: string(item.remote), local: string(item.local) }),
	presetControl: (item) => {
		return withOptional({
			operation: oneOf(["add", "save", "edit", "start", "remove", "absent"], item.operation, "a preset action"),
		}, {
			label: item.label !== undefined ? string(item.label) : undefined,
		});
	},
	replaySessions: (item) => ({ script: oneOf(["reconnecting", "failed", "foreign-output", "exec-output", "exec-exited", "exec-failed", "exec-stopped"], item.script, "a session script") }),
	confirmExecLeave: (item) => ({ choice: oneOf(["stay", "stop"], item.choice, "a leave choice") }),
	requestLauncher: noPayload,
	confirmSessionLeave: (item) => ({ title: string(item.title), choice: oneOf(["stay", "stop"], item.choice, "a leave choice") }),
	configureForward: (item) => ({ remote: string(item.remote), local: item.local === undefined ? "" : plainString(item.local) }),
	pickPodPort: (item) => ({ options: strings(item.options, false), label: string(item.label), local: plainString(item.local) }),
	expectForwardError: (item) => ({ message: string(item.message) }),
	expectForwardBrowser: (item) => ({ url: plainString(item.url) }),
	forwardControl: (item) => {
		return withOptional({
			operation: oneOf(["start", "tryStartWhileLoading", "save", "restore", "stop", "reconnect"], item.operation, "a forward control"),
		}, {
			target: item.target !== undefined ? string(item.target) : undefined,
			local: item.local !== undefined ? string(item.local) : undefined,
		});
	},
	expectForwardState: (item) => {
		return withOptional({
			target: string(item.target), local: string(item.local), status: string(item.status), count: count(item.count),
		}, {
			resolved: item.resolved !== undefined ? string(item.resolved) : undefined,
			url: item.url !== undefined ? string(item.url) : undefined,
		});
	},
	expectForwardNotice: (item) => ({ title: string(item.title), text: string(item.text) }),
	execControl: (item) => {
		return withOptional({
			operation: oneOf(["start", "input", "close", "stop", "select", "custom", "arguments", "shortcut", "run"], item.operation, "an exec control"),
		}, {
			container: item.container !== undefined ? string(item.container) : undefined,
			command: item.command !== undefined ? string(item.command) : undefined,
			data: item.data !== undefined ? string(item.data) : undefined,
			tab: item.tab !== undefined ? count(item.tab) : undefined,
		});
	},
	expectExecState: (item) => {
		return withOptional({
			container: string(item.container), status: string(item.status), contains: item.contains === undefined ? "" : plainString(item.contains),
		}, {
			absent: item.absent !== undefined ? string(item.absent) : undefined,
			command: item.command !== undefined ? string(item.command) : undefined,
		});
	},
	dockControl: (item) => {
		return withOptional({
			operation: oneOf(["collapse", "expand", "switchFocus", "key", "drag", "openLogs", "showLogs", "anotherLogs", "reconnectLogs", "scrollTabs"], item.operation, "a dock control"),
		}, {
			key: item.key !== undefined ? oneOf(["ArrowUp", "ArrowDown", "Home", "End"], item.key, "a dock resize key") : undefined,
			// `scrollTabs` turns a plain vertical wheel over the tab strip until this end.
			to: item.to !== undefined ? oneOf(["start", "end"], item.to, "an end of the tab strip") : undefined,
			size: item.size !== undefined ? count(item.size) : undefined,
		});
	},
	// The visible docked stream's line count and one rendered line.
	expectDockLogs: (item) => {
		return withOptional({ lines: count(item.lines) }, { contains: item.contains !== undefined ? string(item.contains) : undefined });
	},
	// `tabs` lists each tab's exact accessible name in order. `visibleTab` is the index of a tab
	// that fits in the strip with its close button.
	expectDock: (item) => {
		return withOptional({ tabs: strings(item.tabs, true) }, {
			collapsed: item.collapsed !== undefined ? boolean(item.collapsed) : undefined,
			size: item.size !== undefined ? count(item.size) : undefined,
			note: item.note !== undefined ? string(item.note) : undefined,
			restart: item.restart !== undefined ? boolean(item.restart) : undefined,
			visibleTab: item.visibleTab !== undefined ? count(item.visibleTab) : undefined,
			focus: item.focus !== undefined ? oneOf(["terminal", "tab"], item.focus, "a dock focus target") : undefined,
		});
	},
	expectLiveState: (item) => {
		return withOptional({
			label: string(item.label),
		}, {
			singleLineSlot: item.singleLineSlot !== undefined ? boolean(item.singleLineSlot) : undefined,
			notice: item.notice !== undefined ? string(item.notice) : undefined,
		});
	},
	expectLiveMenu: (item) => ({ message: string(item.message) }),
	replayLiveData: (item) => ({ script: oneOf(LIVE_SCRIPTS, item.script, "a live script") }),
} satisfies StepParsers;
