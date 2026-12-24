import { once } from "node:events";
import { createServer, request as httpRequest } from "node:http";

/** Where the connection breaks. `afterResponse`: the server answered and the client never hears it. `afterSend`: both sides lose it as soon as the request left. */
export type DropPoint = "afterResponse" | "afterSend";

/**
 * A loopback proxy in front of kubecove-server that breaks the connection of one command. The client
 * cannot tell whether its write was stored, which is the case the specs need.
 */
export async function startDroppingProxy(upstream: string, command: string, drop: DropPoint) {
	const target = new URL(upstream);
	const answered: number[] = [];
	const seen = { sent: 0, answered };
	const server = createServer(async (incoming, outgoing) => {
		const chunks: Buffer[] = [];
		for await (const chunk of incoming) chunks.push(Buffer.from(chunk));
		const dropped = incoming.url === `/api/v1/invoke/${command}`;
		const forwarded = httpRequest({
			hostname: target.hostname, port: target.port, method: incoming.method, path: incoming.url,
			// The server checks both against its own address.
			headers: { ...incoming.headers, host: target.host, origin: target.origin },
		});
		const lose = () => { incoming.socket.destroy(); forwarded.destroy(); };
		forwarded.on("error", () => outgoing.destroy());
		forwarded.on("response", (response) => {
			if (!dropped) { outgoing.writeHead(response.statusCode ?? 502, response.headers); response.pipe(outgoing); return; }
			response.resume();
			response.on("end", () => { seen.answered.push(response.statusCode ?? 0); lose(); });
		});
		forwarded.end(Buffer.concat(chunks), () => {
			if (!dropped) return;
			seen.sent += 1;
			if (drop === "afterSend") setImmediate(lose);
		});
	});
	server.listen(0, "127.0.0.1");
	await once(server, "listening");
	const address = server.address();
	if (!(address instanceof Object)) throw new Error("the proxy did not bind a TCP port");
	return {
		origin: `http://127.0.0.1:${address.port}`,
		seen,
		close: async () => { server.closeAllConnections(); server.close(); await once(server, "close"); },
	};
}
