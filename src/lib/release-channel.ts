let appUpdatesEnabledForTests = false;

export function isAppUpdatesEnabled(): boolean {
	return appUpdatesEnabledForTests;
}

export function setAppUpdatesEnabledForTests(enabled: boolean): void {
	appUpdatesEnabledForTests = enabled;
}
