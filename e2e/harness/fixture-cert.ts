import { chmod } from "node:fs/promises";
import { join } from "node:path";

/** A certificate for 127.0.0.1 that the runner makes and trusts only for its own processes. */
export async function createFixtureCertificate(directory: string, signal: AbortSignal) {
	const key = join(directory, "key.pem");
	const cert = join(directory, "cert.pem");
	const certificate = Bun.spawn([
		"openssl", "req", "-x509", "-config", join(import.meta.dir, "fixture-cert.cnf"),
		"-newkey", "rsa:2048", "-sha256", "-nodes", "-keyout", key, "-out", cert,
	], { stdout: "ignore", stderr: "pipe", signal, killSignal: "SIGKILL" });
	const [code, error] = await Promise.all([certificate.exited, new Response(certificate.stderr).text()]);
	signal.throwIfAborted();
	if (code !== 0) throw new Error(`Fixture certificate generation failed: ${error}`);
	await chmod(key, 0o600);
	return { key, cert };
}
