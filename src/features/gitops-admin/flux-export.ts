import type { FluxAdminExport, FluxExportPurpose } from "@/lib/gitops-admin-types";

export const PURPOSES = ["bootstrap", "upgrade", "recovery"] as const satisfies readonly FluxExportPurpose[];

/** The last part of the path, or the whole path when two files share it. */
export function downloadName(path: string, files: FluxAdminExport["files"]): string {
	const base = (value: string) => value.split("/").at(-1) || value;
	const shared = files.filter((file) => base(file.path) === base(path)).length > 1;
	return shared ? path.replaceAll("/", "-") : base(path);
}

export function downloadFile(name: string, content: string): void {
	const url = URL.createObjectURL(new Blob([content], { type: "text/yaml;charset=utf-8" }));
	try {
		const link = document.createElement("a");
		link.href = url;
		link.download = name;
		link.click();
	} finally {
		setTimeout(() => URL.revokeObjectURL(url), 0);
	}
}
