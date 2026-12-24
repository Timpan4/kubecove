import { operatorObjects } from "./recovery-fixtures";
import type { Lab } from "./recovery-session";

/** Lets the restricted account read and write one kind of object, and returns how to take the write away again. */
export async function temporaryGrant(lab: Lab, grant: { name: string; group: string; resource: string; verb: string; resourceName?: string; namespace?: string }) {
	const { name, group, resource, verb, resourceName, namespace } = grant;
	const shared = { group, resources: [resource], resourceName, namespace };
	const permission = `${resource}${group ? `.${group}` : ""}${resourceName ? `/${resourceName}` : ""}`;
	await lab.create([...operatorObjects({ ...shared, name: `${name}-read`, verbs: ["get"] }), ...operatorObjects({ ...shared, name: `${name}-write`, verbs: [verb] })]);
	await lab.allowed(verb, permission, namespace, true);
	return async () => {
		await lab.remove({ kind: namespace ? "rolebinding" : "clusterrolebinding", name: `${name}-write`, namespace });
		await lab.allowed(verb, permission, namespace, false);
	};
}
