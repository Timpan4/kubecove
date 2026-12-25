//! A generic OpenID Connect provider without a login page: the test names the person.
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import type { JsonObject } from "../../src/lib/types";
import type { Certificates } from "./api-server";

export interface Person {
	sub: string;
	name?: string;
	groups?: string[];
	/** A second audience, for the API server that receives the token. */
	audience?: string;
}

const encode = (value: JsonObject) => Buffer.from(JSON.stringify(value)).toString("base64url");

export function startProvider(port: number, certificates: Certificates, clientId: string, address = { host: "localhost", listen: "127.0.0.1" }) {
	const issuer = `https://${address.host}:${port}/`;
	const { privateKey, publicKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
	const jwk = publicKey.export({ format: "jwk" });
	const codes = new Map<string, { person: Person; nonce: string }>();
	const people = new Map<string, Person>();
	const arriving = new Map<string, Person>();
	let serial = 0;

	function idToken(person: Person, nonce?: string): string {
		const now = Math.floor(Date.now() / 1000);
		const claims: JsonObject = { iss: issuer, sub: person.sub, aud: person.audience ? [clientId, person.audience] : [clientId], azp: clientId, iat: now, exp: now + 3600 };
		if (person.name) claims.name = person.name;
		if (person.groups) claims.groups = person.groups;
		if (nonce) claims.nonce = nonce;
		const input = `${encode({ alg: "RS256", kid: "test", typ: "JWT" })}.${encode(claims)}`;
		return `${input}.${sign("sha256", Buffer.from(input), privateKey).toString("base64url")}`;
	}

	const server = Bun.serve({
		hostname: address.listen,
		port,
		tls: { cert: Bun.file(certificates.cert), key: Bun.file(certificates.key) },
		async fetch(request) {
			const url = new URL(request.url);
			if (url.pathname === "/.well-known/openid-configuration") {
				return Response.json({
					issuer, authorization_endpoint: `${issuer}authorize`, token_endpoint: `${issuer}token`, jwks_uri: `${issuer}jwks`,
					response_types_supported: ["code"], subject_types_supported: ["public"], id_token_signing_alg_values_supported: ["RS256"],
				});
			}
			if (url.pathname === "/jwks") return Response.json({ keys: [{ ...jwk, kid: "test", use: "sig", alg: "RS256" }] });
			if (url.pathname === "/authorize") {
				const code = createHash("sha256").update(`${++serial}`).digest("hex");
				const state = url.searchParams.get("state") ?? "";
				const person = arriving.get(state);
				if (!person) return new Response(null, { status: 400 });
				codes.set(code, { person, nonce: url.searchParams.get("nonce") ?? "" });
				const back = new URL(url.searchParams.get("redirect_uri") ?? "");
				back.searchParams.set("code", code);
				back.searchParams.set("state", state);
				return new Response(null, { status: 302, headers: { Location: back.toString() } });
			}
			if (url.pathname === "/token") {
				const form = new URLSearchParams(await request.text());
				const refreshed = people.get(form.get("refresh_token") ?? "");
				const granted = codes.get(form.get("code") ?? "");
				const person = refreshed ?? granted?.person;
				if (!person) return Response.json({ error: "invalid_grant" }, { status: 400 });
				people.set(person.sub, person);
				return Response.json({ access_token: "unused", token_type: "Bearer", expires_in: 3600, refresh_token: person.sub, id_token: idToken(person, granted?.nonce) });
			}
			return new Response(null, { status: 404 });
		},
	});
	return {
		issuer,
		/** Completes this authorization request as `person`. */
		authorizeAs(authorizationUrl: string, person: Person): string {
			arriving.set(new URL(authorizationUrl).searchParams.get("state") ?? "", person);
			return authorizationUrl;
		},
		stop: () => server.stop(true),
	};
}
