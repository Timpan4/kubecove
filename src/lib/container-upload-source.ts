import type { ContainerUploadSource } from "./container-files-types";

// `crypto.subtle` needs the whole file in memory and a secure context, and KubeCove also runs over
// plain HTTP on a private network. Rust checks the bytes again, so this digest guards nothing alone.

function fractionBits(value: number): number {
	return ((value - Math.floor(value)) * 2 ** 32) >>> 0;
}

function primes(count: number): number[] {
	const found: number[] = [];
	for (let candidate = 2; found.length < count; candidate++) {
		if (found.every((prime) => candidate % prime !== 0)) found.push(candidate);
	}
	return found;
}

const ROUND = Uint32Array.from(primes(64), (prime) => fractionBits(Math.cbrt(prime)));
const INITIAL = Uint32Array.from(primes(8), (prime) => fractionBits(Math.sqrt(prime)));

/** SHA-256 over chunks of any size. */
export class Sha256 {
	private readonly state = INITIAL.slice();
	private readonly words = new Uint32Array(64);
	private readonly block = new Uint8Array(64);
	private readonly view = new DataView(this.block.buffer);
	private filled = 0;
	private length = 0;

	update(chunk: Uint8Array): this {
		this.length += chunk.length;
		for (let offset = 0; offset < chunk.length;) {
			const taken = Math.min(64 - this.filled, chunk.length - offset);
			this.block.set(chunk.subarray(offset, offset + taken), this.filled);
			this.filled += taken;
			offset += taken;
			if (this.filled === 64) this.compress();
		}
		return this;
	}

	hex(): string {
		const bits = BigInt(this.length) * 8n;
		this.block[this.filled++] = 0x80;
		if (this.filled > 56) {
			this.block.fill(0, this.filled);
			this.compress();
		}
		this.block.fill(0, this.filled, 56);
		this.view.setBigUint64(56, bits);
		this.compress();
		return Array.from(this.state, (word) => word.toString(16).padStart(8, "0")).join("");
	}

	private compress(): void {
		const { words: w, state } = this;
		for (let i = 0; i < 16; i++) w[i] = this.view.getUint32(i * 4);
		for (let i = 16; i < 64; i++) {
			const x = w[i - 15], y = w[i - 2];
			const s0 = ((x >>> 7) | (x << 25)) ^ ((x >>> 18) | (x << 14)) ^ (x >>> 3);
			const s1 = ((y >>> 17) | (y << 15)) ^ ((y >>> 19) | (y << 13)) ^ (y >>> 10);
			w[i] = w[i - 16] + s0 + w[i - 7] + s1;
		}
		let [a, b, c, d, e, f, g, h] = state;
		for (let i = 0; i < 64; i++) {
			const s1 = ((e >>> 6) | (e << 26)) ^ ((e >>> 11) | (e << 21)) ^ ((e >>> 25) | (e << 7));
			const t1 = (h + s1 + ((e & f) ^ (~e & g)) + ROUND[i] + w[i]) | 0;
			const s0 = ((a >>> 2) | (a << 30)) ^ ((a >>> 13) | (a << 19)) ^ ((a >>> 22) | (a << 10));
			const t2 = (s0 + ((a & b) ^ (a & c) ^ (b & c))) | 0;
			h = g; g = f; f = e; e = (d + t1) | 0;
			d = c; c = b; b = a; a = (t1 + t2) | 0;
		}
		for (const [i, value] of [a, b, c, d, e, f, g, h].entries()) state[i] += value;
		this.filled = 0;
	}
}

/** Reads the picked file once, in chunks, for the upload review. */
export async function containerUploadSource(file: File, signal?: AbortSignal): Promise<ContainerUploadSource> {
	const hash = new Sha256();
	const reader = file.stream().getReader();
	try {
		for (;;) {
			signal?.throwIfAborted();
			const { done, value } = await reader.read();
			if (done) break;
			hash.update(value);
		}
	} finally {
		reader.releaseLock();
	}
	return { fileName: file.name, size: file.size, sha256: hash.hex() };
}
