import type { PlanInputFile } from "@/lib/plans-types";

/** Downloads each file of an export. The backend made them, so credentials in addresses are already gone. */
export function downloadFiles(files: readonly PlanInputFile[]): void {
	for (const { path, content } of files) {
		const url = URL.createObjectURL(new Blob([content], { type: "application/yaml;charset=utf-8" }));
		const link = document.createElement("a");
		link.href = url;
		// A download has no folders.
		link.download = path.split("/").at(-1) ?? path;
		document.body.append(link);
		link.click();
		link.remove();
		setTimeout(() => URL.revokeObjectURL(url), 1_000);
	}
}
