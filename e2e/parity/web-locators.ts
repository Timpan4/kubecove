import type { Page } from "playwright-core";

const paletteLabel = "Search views, namespaces, resources, and actions";
export const paletteButton = (page: Page) => page.getByRole("button", { name: paletteLabel, exact: true });
export const paletteInput = (page: Page) => page.getByPlaceholder(paletteLabel + "...", { exact: true });

export function escapeRegExp(text: string) { return text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"); }
