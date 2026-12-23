import { type StepParsers, string } from "./contract-values";

export const diagnosisSteps = {
	/** Clicks a control of the Details diagnosis by its accessible name. */
	clickDiagnosis: (item) => ({ label: string(item.label) }),
	/** Text inside the diagnosis itself; conditions and Events can repeat it elsewhere in Details. */
	expectDiagnosisText: (item) => ({ text: string(item.text) }),
	/** The Logs tab streams this container, not the first one of the Pod. */
	expectLogContainer: (item) => ({ container: string(item.container) }),
} satisfies StepParsers;
