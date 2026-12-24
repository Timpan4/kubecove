/** Signed-in identity, access refusals and `users.kubecove.io` management (ADR 0056). */

export type AccessRoute = "local" | "sharedAccount" | "forwardedToken" | "impersonation";
export type AccessRefusalReason =
	| "userNotCreated"
	| "blocked"
	| "noAccess"
	| "identityConflict"
	| "invalidIdentity"
	| "usernameNotAllowed"
	| "directoryUnavailable"
	| "groupsStale";
export type IgnoredGroupReason = "invalidName" | "reservedName" | "notAllowed";

export interface IgnoredGroup {
	name: string;
	reason: IgnoredGroupReason;
}

export interface SignedInUser {
	issuer: string;
	subject: string;
	displayName?: string;
	/** The deterministic `metadata.name` of this identity's `User`. */
	userName: string;
	/** Where `User` objects live, when the server uses them. */
	usersNamespace?: string;
	groupsClaim: string;
	ignoredGroups: IgnoredGroup[];
	groupsOverage: boolean;
}

/** A verified sign-in that may not open a session. The server writes the help text. */
export interface AccessRefusal {
	reason: AccessRefusalReason;
	title: string;
	message: string;
	nextSteps: string[];
	user: SignedInUser;
}

/** What a read-only deployment still allows. */
export interface ReadOnlyCap {
	secrets: boolean;
	exec: boolean;
	userManagement: boolean;
	writeNamespaces: string[];
}

export interface AccountSession {
	id: string;
	current: boolean;
	connected: boolean;
	openedAt: string;
}

export interface MyAccount {
	route: AccessRoute;
	user: SignedInUser | null;
	kubernetesUsername: string | null;
	kubernetesGroups: string[];
	identityError?: string;
	hasVisibleAccess: boolean | null;
	readOnlyCap: ReadOnlyCap | null;
	sessions: AccountSession[];
}

export type KubecoveUserState = "waiting" | "active" | "blocked";

export interface KubecoveUser {
	name: string;
	issuer: string;
	subject: string;
	displayName: string | null;
	state: KubecoveUserState;
	/** False for a person who signed in while automatic creation is off. */
	exists: boolean;
	/** KubeCove ignores an object whose name does not match its issuer and subject. */
	nameMatches: boolean;
	kubernetesUsername: string | null;
	groups: string[];
	blocked: boolean;
	signInsNotBefore: string | null;
	lastSignInTime: string | null;
	resourceVersion: string | null;
	isSelf: boolean;
}

export interface KubecoveUsers {
	namespace: string;
	users: KubecoveUser[];
	canCreate: boolean;
	canUpdate: boolean;
	readOnlyReason: string | null;
	/** Assigned groups apply only when the server impersonates its users. */
	assignsGroups: boolean;
}

export type KubecoveUserChange =
	| { kind: "create"; issuer: string; subject: string }
	| { kind: "setGroups"; groups: string[] }
	| { kind: "block" }
	| { kind: "unblock" }
	| { kind: "signOutEverywhere" };

export interface KubecoveUserUpdate {
	name: string;
	/** The version the admin reviewed. Null only when creating. */
	resourceVersion: string | null;
	change: KubecoveUserChange;
	/** Repeats `name`, set by the confirmation dialog. */
	confirmation: string;
}
