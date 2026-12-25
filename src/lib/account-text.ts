//! Account text shared by My Account, Users and the refusal screen (ADR 0056). The desktop
//! client keeps the same text, and the shared parity scenarios hold both to it.
import type { AccessRoute, IgnoredGroupReason, KubecoveUser, KubecoveUserChange, KubecoveUserState, MyAccount, ReadOnlyCap, SignedInUser } from "./account-types";

const ROUTES = {
	local: "KubeCove uses this computer's kubeconfig. Nobody is signed in.",
	sharedAccount: "Everyone who can open this server uses the same Kubernetes account.",
	forwardedToken: "Kubernetes checks your ID token on every request.",
	impersonation: "The server acts as you. Your Kubernetes RBAC decides what you can do.",
} satisfies Record<AccessRoute, string>;

const IGNORED = {
	invalidName: "not a valid group name",
	reservedName: "names that start with system: or kubecove: are reserved",
	notAllowed: "not on this deployment's group allowlist",
} satisfies Record<IgnoredGroupReason, string>;

export const USER_STATES = { waiting: "Waiting", active: "Active", blocked: "Blocked" } satisfies Record<KubecoveUserState, string>;

export const GROUPS_OVERAGE = "Your identity provider left out your groups because you have too many. Roles bound to those groups may not apply.";
export const GROUPS_HINT = "One group per line, such as kubecove:viewers.";
export const NO_VISIBLE_ACCESS_TITLE = "No visible access";
export const NO_VISIBLE_ACCESS =
	"You are signed in, but Kubernetes shows nothing you can read. Ask an admin to bind a role to your username or one of your groups. This check cannot see access limited to other namespaces.";
export const USERS_FORBIDDEN = "Your Kubernetes RBAC does not allow you to list users.kubecove.io, so you cannot manage users here.";
export const NAME_MISMATCH = "This object's name does not match its issuer and subject, so KubeCove ignores it.";
export const NOT_SIGNED_IN_YET = "Never signed in";

export const SIGN_OUT_EVERYWHERE = {
	title: "Sign out everywhere?",
	message: "This ends all your KubeCove sessions on this server, including this one. You then sign in again.",
	confirm: "Sign out of all sessions",
};

export function accountTitle(account: MyAccount): string {
	if (account.user) return personLabel(account.user);
	return account.route === "local" ? "This computer" : "Shared Kubernetes account";
}

export function routeText(route: AccessRoute): string {
	return ROUTES[route];
}

export function personLabel(person: Pick<SignedInUser, "displayName" | "subject"> | KubecoveUser): string {
	return person.displayName || person.subject;
}

export function ignoredGroupText(group: { name: string; reason: IgnoredGroupReason }): string {
	return `${group.name || "(empty)"}: ${IGNORED[group.reason]}`;
}

export function readOnlyText(cap: ReadOnlyCap): string {
	const allowed = [
		cap.secrets && "reading Secrets",
		cap.exec && "terminals and port forwards",
		cap.userManagement && "managing users",
		cap.writeNamespaces.length > 0 && `changes in ${cap.writeNamespaces.join(", ")}`,
	].filter((item) => item !== false);
	return `This KubeCove deployment is read-only, whatever your Kubernetes RBAC allows.${allowed.length > 0 ? ` Exceptions: ${allowed.join(", ")}.` : ""}`;
}

export interface ChangeReview {
	title: string;
	message: string;
	confirm: string;
}

/** What the confirmation dialog says before a change is sent. */
export function reviewChange(user: KubecoveUser, kind: KubecoveUserChange["kind"]): ChangeReview {
	const name = personLabel(user);
	switch (kind) {
		case "create":
			return {
				title: `Create a user for ${name}?`,
				message: "They can open a session once their own groups, or groups you assign, give them access.",
				confirm: "Create user",
			};
		case "setGroups":
			return {
				title: `Edit groups for ${name}`,
				message: user.isSelf
					? "Kubernetes gives you every role bound to these groups. Your open sessions end, including this one, so the change applies at once."
					: "Kubernetes gives them every role bound to these groups. Their open sessions end so the change applies at once.",
				confirm: "Save groups",
			};
		case "block":
			return {
				title: `Block ${name}?`,
				message: "Their sessions, live streams and terminals end now, and they cannot open a session until you unblock them.",
				confirm: "Block user",
			};
		case "unblock":
			return { title: `Unblock ${name}?`, message: "They can open a session again with their current access.", confirm: "Unblock user" };
		case "signOutEverywhere":
			if (user.isSelf) return SIGN_OUT_EVERYWHERE;
			return {
				title: `Sign ${name} out everywhere?`,
				message: "Every sign-in they made before now ends. They can sign in again.",
				confirm: "Sign out user",
			};
	}
}

/** The groups in an edited list, one per line. */
export function parseGroups(text: string): string[] {
	return [...new Set(text.split("\n").filter((line) => line.length > 0))];
}

/** Why an edited list cannot be saved. The server and the `User` CRD check it again. */
export function groupsProblem(groups: readonly string[]): string | null {
	if (groups.length > 16) return "Add at most 16 groups.";
	if (groups.some((group) => group.length > 256)) return "Use at most 256 characters per group name, including the kubecove: prefix.";
	const invalid = groups.find((group) => !/^kubecove:[\x21-\x7e](?:[\x20-\x7e]*[\x21-\x7e])?$/.test(group));
	return invalid === undefined ? null : `"${invalid}" is not a KubeCove group. Names start with kubecove: and use printable ASCII.`;
}
