import { expect, test } from "bun:test";
import { inspectionSections, type GatewayTarget } from "./gateway-inspection";
import { gatewayInspections } from "./tauri-dev-mock-gateway";

test("only objects of the missing kind are offered as similar", () => {
	const checkout = structuredClone(gatewayInspections[0]);
	const missing = checkout.route?.rules[0]?.backends[1];
	if (!missing) throw new Error("the fixture lacks its missing backend");
	const [service] = missing.next;
	const grant: GatewayTarget = { ...service, name: "allow", resourceKind: { ...service.resourceKind, kind: "ReferenceGrant" } };
	missing.next = [service, grant];
	const card = inspectionSections(checkout).flatMap((section) => section.cards).find((item) => item.title === "Service payments/payments-ledger:80");
	expect(card?.similar).toEqual([service]);
	expect(card?.next).toEqual([grant]);
});
