import type { MyAccount } from "@/lib/account-types";
import { messageFromError } from "@/lib/error-redaction";
import { createTauriClient, getMyAccount } from "@/lib/tauri";

/** Reads My Account. A newer read replaces the result of an older one. */
export class AccountRead {
	account = $state<MyAccount | null>(null);
	error = $state<string | null>(null);
	loading = $state(false);
	#client = createTauriClient();
	#reads = 0;

	async load(clusterContext?: string): Promise<void> {
		const read = ++this.#reads;
		this.loading = true;
		this.error = null;
		try {
			const account = await getMyAccount(this.#client, clusterContext);
			if (read === this.#reads) this.account = account;
		} catch (reason) {
			if (read === this.#reads) this.error = messageFromError(reason);
		} finally {
			if (read === this.#reads) this.loading = false;
		}
	}
}
