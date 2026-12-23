import { count, oneOf, type StepParsers } from "./contract-values";

const FOCUS_CONTROLS = ["Open details for Application platform-cilium in argocd", "Edit namespace scope", "Live updates and refresh options", "Restart evidence", "Total"] as const;
export type FocusControl = (typeof FOCUS_CONTROLS)[number];

const control = (item: { control?: unknown }) => ({ control: oneOf(FOCUS_CONTROLS, item.control, "a keyboard focus control") });

export const keyboardFocusSteps = {
	/** Presses Tab until the control has focus. */
	tabToControl: control,
	pressFocusedControl: (item) => ({ key: oneOf(["Enter", "Space"] as const, item.key, "an activation key") }),
	/** Presses Tab `presses` times and checks after each that focus is still in the open popover. */
	tabInsidePopover: (item) => ({ presses: count(item.presses) }),
	escapePopover: control,
} satisfies StepParsers;
