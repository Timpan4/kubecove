import type { WebActions } from "./web-action";

export const diagnosisActions = {
	async clickDiagnosis(page, step) {
		await page.getByRole("region", { name: "Diagnosis", exact: true }).getByRole("button", { name: step.label, exact: true }).click();
	},
	async expectDiagnosisText(page, step) {
		await page.getByRole("region", { name: "Diagnosis", exact: true }).getByText(step.text, { exact: true }).first().waitFor();
	},
	async expectLogContainer(page, step) {
		await page.getByRole("combobox", { name: "Log container", exact: true }).filter({ hasText: step.container }).waitFor();
	},
} satisfies Partial<WebActions>;
