// Exports the storage diagnosis of every claim and Pod in the browser mocks, keyed as the GPUI fixture looks them up.
import { hasStorageDiagnosis, type StorageDiagnosis } from "../../../src/lib/storage-diagnosis";
import { getStorageDiagnosis, type TauriClient } from "../../../src/lib/tauri";
import type { ResourceSummary } from "../../../src/lib/types";

export async function exportStorage(client: TauriClient, rows: ResourceSummary[]): Promise<StorageDiagnosis[]> {
	return Promise.all(rows.filter(hasStorageDiagnosis).map((row) =>
		getStorageDiagnosis(client, row.cluster, row.kind, row.name, row.namespace ?? "")
	));
}
